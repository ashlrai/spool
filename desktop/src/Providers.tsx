import { useEffect, useMemo, useRef, useState } from 'react'
import { Check, ChevronLeft, ChevronRight, CircleAlert, Copy, KeyRound, Monitor, Network, RefreshCw, Search, X } from 'lucide-react'
import { useLasting } from './lasting'
import { Brand, brandKey } from './brands'
import { absolute, elapsed, formatNum, ownName, pretty, workerName } from './model'
import { hostName } from './names'
import type { Reading, Snapshot } from './types'
import { Dot, Empty, IconButton, WorkerLabel } from './ui'

const prices = {free:'Free',low:'Low',medium:'Medium',high:'High',unknown:'Unknown'} as const
type Tier = keyof typeof prices
const tiers = Object.keys(prices) as Tier[]
type Family = {id:string; tiers:Partial<Record<Tier,string[]>>}
type Devin = {version:number; observed_at:number; plan:string; families:Family[]; other:number}
type Grok = {
  version:number; observed_at:number; cli:'ok'|'missing'|'unsupported'|'failed'|'timeout'
  cli_version:string|null; usage:'offline'|'missing'|'unsupported'|'failed'|'unrecognized'|'timeout'|'invalid_response'|'missing_home'
  used_percent:number|null; reset_at:number|null; cloud_key:boolean; billing:'unknown'
}
type Cloud = {
  version:number; observed_at:number; cloud_key:boolean
  state:'ok'|'missing'|'unauthorized'|'forbidden'|'rate_limited'|'failed'|'timeout'|'invalid_response'|'offline'
  models:string[]; billing:'unknown'
}
type Catalog = {version:number; observed_at:number; devin:Devin|null; grok:Grok|null; cloud:Cloud|null}
type Account = {
  billing:string; slots:number; active:number; spent:number; limit:number
  workers:Record<string,{enabled:boolean;host:string;model:string|null;windows:string[];included_only:boolean}>
  windows:Record<string,Reading>
}
export type ProviderReport = {
  version:number; as_of:number; pool_sha256:string
  machines:Record<string,Catalog|{scan_failed:true}|null>
  accounts:Record<string,Account>
  settings:{grok_build:{configured:boolean}}
  /** What the pool has of each maker: a worker whose sessions run there, only one that runs here, or none. */
  sessions?:Record<string,keyof typeof routes>
}
type Props = {
  data:ProviderReport|null; snapshot:Snapshot; busy:boolean; allIn:boolean
  onCloud:()=>void; onWorker:(id:string)=>void; onSettings:()=>void
  onCopy?:(text:string)=>Promise<boolean>
  onGrok?:()=>void
}
type Model = {uid:string; family:string; tier:Tier}
type Scope = Pick<Props,'snapshot'|'onWorker'> & {report:ProviderReport; host:string}
const PAGE_SIZE = 30
const HOSTED = 'https://github.com/ashlrai/spool/blob/main/docs/hosted.md#sessions-in-the-cloud'
const routes = {hosted_session:['good','Set up'],local:['dim','Only local'],none:['dim','Not set up']} as const
const local = 'local'

function Seen({at,now}:{at:number;now:number}) {
  return <span title={absolute(at)} className="pvSeen">{at>now+120?'Its clock is ahead':'Read '+elapsed(at,now)}</span>
}

/** The agents on this computer that use an account, or one model of it. */
function Workers({scope,groups,model}:{scope:Scope;groups:string[];model?:string}) {
  const {host,report,snapshot,onWorker}=scope
  const routes=groups.flatMap(group=>Object.entries(report.accounts[group]?.workers??{}))
    .filter(([,route])=>route.host===host&&(!model||route.model===model))
  const active=routes.filter(([id,route])=>route.enabled&&Object.hasOwn(snapshot.workers,id)
    &&(snapshot.workers[id].peer??local)===host)
  if(!active.length)return <span className="pvSeen">{routes.length?'Its agent is off':'No agent uses it'}</span>
  return <div className="pvWorkers"><span className="pvSeen">Used by</span>{active.map(([id,r])=>
    <button type="button" className="link" key={id} onClick={()=>onWorker(id)}
      title={r.model?'Works with '+r.model:'Open '+workerName(id)}>
      <WorkerLabel id={id}/>
    </button>)}</div>
}

async function copyText(text:string,onCopy:Props['onCopy']){
  try {
    if(onCopy)return await onCopy(text)
    await navigator.clipboard.writeText(text)
    return true
  } catch {return false}
}

function PreviewCommand({uid,host,devin,onCopy,now}:{
  uid:string;host:string;devin:Devin;onCopy:Props['onCopy'];now:number
}){
  const [copied,setCopied]=useState<boolean|null>(null)
  const recent=devin.observed_at<=now&&now-devin.observed_at<=300
  // Recheck the public ID grammar at the clipboard boundary. The placeholder
  // deliberately fails native absolute-path validation until the user edits it.
  if(!['pro','max'].includes(devin.plan)||!/^[a-z0-9][a-z0-9._-]{0,126}$/.test(uid)||
    uid.includes('..')||/^(?:swe)(?:$|[._-])|(?:^|[._-])(?:default|latest|auto)$/.test(uid))return null
  const command='spool init devin-preview --track devin-'+devin.plan+
    ' --all-in --connect devin --devin-workspace "TRUSTED_EMPTY_FOLDER" --devin-preview '+uid
  return <div className="pvPreview">
    <strong>Free in Devin, {absolute(devin.observed_at)}</strong>
    {recent?<><p>Put the full path of an empty folder in place of TRUSTED_EMPTY_FOLDER. The new factory tries this one model.</p>
      {host!==local&&<p>It is free on {host}. Devin on this computer must list it as free as well.</p>}
      <button type="button" className="link" onClick={async()=>setCopied(await copyText(command,onCopy))}>
        {copied?<Check size={14}/>:<Copy size={14}/>}Copy preview command
      </button>
      {copied!==null&&<small role="status">{copied?'Copied. Nothing was started.':'Select and copy the command below.'}</small>}
      {copied===false&&<code>{command}</code>}
    </>:<p>Check models to get a current command for it.</p>}
  </div>
}

function Variant({model,devin,onCopy,scope,now,change}:{
  model:Model;devin:Devin;onCopy:Props['onCopy'];scope:Scope;now:number;change?:string
}) {
  const {uid,family,tier}=model
  const [copied,setCopied]=useState<'idle'|'success'|'manual'>('idle')
  const uidText=useRef<HTMLInputElement>(null)
  useEffect(()=>{
    if(copied!=='success')return
    const handle=window.setTimeout(()=>setCopied('idle'),2200)
    return ()=>window.clearTimeout(handle)
  },[copied])
  async function copy(){
    const ok=await copyText(uid,onCopy)
    setCopied(ok?'success':'manual')
    if(!ok)uidText.current?.select()
  }
  const swe=/^swe(?:$|[._-])/.test(uid)||/^swe(?:$|[._-])/.test(family)
  const note = tier==='unknown'?'Devin names no price. Look there before you choose it.':
    tier!=='free'?'It uses up your Devin plan. Look at the on-demand settings there before you choose it.':
    !['max','pro','team','teams'].includes(devin.plan)?'Listed as free. Your plan does not say whether it is included.':
    swe?'Included in your plan in Devin CLI and Devin Desktop. This does not cover Devin Cloud sessions. Spool checks that again before each job.':
    'Prices can change. A preview checks that it is still free before each prompt.'
  return <aside className="pvVariant" aria-label="Selected Devin model">
    <div className="pvVariantHead">
      <Brand id={brandKey(family)??brandKey(uid)??'devin'} size={24}/>
      <div><small>Family</small><strong>{family}</strong></div>
      <span className={'pvPrice '+tier}>{prices[tier]}</span>
    </div>
    <div className="pvCopy">
      <label>Model ID<input value={uid} ref={uidText} readOnly onFocus={e=>e.target.select()}/></label>
      <button type="button" className="btn" onClick={copy} aria-label="Copy model ID">
        {copied==='success'?<Check size={14}/>:<Copy size={14}/>}{copied==='success'?'Copied':'Copy ID'}
      </button>
    </div>
    <span className="pvFeedback" role="status">{copied==='manual'?'Select the ID and copy it yourself.':copied==='success'?'Copied. No agent was changed.':''}</span>
    {change&&<small className="blue">{change}</small>}
    <p>{note}</p>
    {!swe&&tier==='free'&&<PreviewCommand key={devin.observed_at}
      uid={uid} host={scope.host} devin={devin} onCopy={onCopy} now={now}/>}
    {brandKey(uid)==='zai'&&<p>This one runs through Devin, not through a Z.ai plan.</p>}
    <div className="pvWorkerLine"><Workers scope={scope} groups={['devin','devin-included']} model={uid}/></div>
  </aside>
}

function DevinCatalog({devin,scope,onCopy,now}:{devin:Devin;scope:Scope;onCopy:Props['onCopy'];now:number}) {
  const [query,setQuery]=useLasting('devin.query','')
  const [cost,setCost]=useLasting<Tier|'changes'|''>('devin.cost','')
  const [family,setFamily]=useLasting('devin.family','')
  const [chosen,setChosen]=useLasting('devin.model','')
  const [page,setPage]=useLasting('devin.page',0)
  const list=useRef<HTMLDivElement>(null)
  const rows=useMemo(()=>devin.families.flatMap(f=>tiers.flatMap(tier=>
    (f.tiers[tier]??[]).map(uid=>({uid,family:f.id,tier})))),[devin])
  // Diff consecutive observations for this open machine and plan. An addition
  // here means newly visible to this CLI, independent of any public release.
  const previous=useRef<{at:number;tiers:Map<string,Tier>}|null>(null)
  const [delta,setDelta]=useState(new Map<string,string>())
  useEffect(()=>{
    const before=previous.current
    if(before&&before.at>=devin.observed_at)return
    const next=new Map<string,string>()
    if(before){
      const at=absolute(before.at)
      for(const row of rows){
        const tier=before.tiers.get(row.uid)
        if(!tier)next.set(row.uid,'New since '+at)
        else if(tier!==row.tier)next.set(row.uid,'Its price was '+prices[tier].toLowerCase()+' on '+at)
      }
      setDelta(next)
    }
    previous.current={at:devin.observed_at,tiers:new Map(rows.map(r=>[r.uid,r.tier]))}
  },[devin.observed_at,rows])
  const familyId=devin.families.some(f=>f.id===family)?family:''
  const search=useMemo(()=>{
    const words=query.trim().toLowerCase().split(/\s+/)
    return rows.filter(r=>(!familyId||r.family===familyId)&&words.every(w=>r.uid.includes(w)||r.family.includes(w)))
  },[rows,query,familyId])
  const changes=search.filter(r=>delta.has(r.uid))
  const found=cost==='changes'?changes:cost?search.filter(r=>r.tier===cost):search
  const current=Math.min(page,Math.max(0,Math.ceil(found.length/PAGE_SIZE)-1))
  const start=current*PAGE_SIZE
  const visible=found.slice(start,start+PAGE_SIZE)
  const pick=visible.find(r=>r.uid===chosen)??visible[0]
  useEffect(()=>{if(list.current)list.current.scrollTop=0},[query,cost,familyId,current])
  const reset=()=>{setQuery('');setCost('');setFamily('');setPage(0)}
  const hasPrice=(t:Tier)=>rows.some(r=>r.tier===t)
  return <section className="pvDevin">
    <div className="pvHead">
      <h2><Brand id="devin" size={24}/>Devin CLI <span>{devin.plan==='unknown'?'Plan unknown':pretty(devin.plan)}</span></h2>
      <div className="pvByline">{formatNum(rows.length)} models, {formatNum(devin.families.length)} families</div>
    </div>
    <div className="pvCatalog">
      <div className="pvFilters">
        <label className="pvSearch">
          <Search size={15}/><input type="search" aria-label="Search Devin models" placeholder="Search models" value={query}
            onChange={e=>{setQuery(e.currentTarget.value);setPage(0)}}/>
          {query&&<IconButton text="Clear model search" icon={X} run={()=>{setQuery('');setPage(0)}}/>}
        </label>
        <select aria-label="Devin model family" value={familyId} onChange={e=>{setFamily(e.currentTarget.value);setPage(0)}}>
          <option value="">All families</option>
          {devin.families.map(f=><option key={f.id} value={f.id}>{f.id}</option>)}
        </select>
      </div>
      <div className="pvCosts" role="group" aria-label="Filter by Devin cost tier">
        <button aria-pressed={!cost} onClick={()=>{setCost('');setPage(0)}}>All <span>{formatNum(search.length)}</span></button>
        {(delta.size>0||cost==='changes')&&<button aria-pressed={cost==='changes'} onClick={()=>{setCost('changes');setPage(0)}}>
          Changes <span>{formatNum(changes.length)}</span>
        </button>}
        {tiers.filter(t=>hasPrice(t)||t===cost).map(t=><button aria-pressed={cost===t} key={t}
          onClick={()=>{setCost(cost===t?'':t);setPage(0)}}>
          <i className={'dot '+t}/>{prices[t]} <span>{formatNum(search.filter(r=>r.tier===t).length)}</span>
        </button>)}
      </div>
      {!pick?<Empty title="No model matches" body="Try another word or price.">
        <button className="btn" onClick={reset}>Clear filters</button>
      </Empty>:<div className="pvSplit">
        <div className="pvIndex">
          <div ref={list} className="pvRows" role="group" aria-label="Devin model variants">
            {visible.map(row=><button type="button" key={row.uid} title={row.uid} aria-pressed={pick.uid===row.uid}
              onClick={()=>setChosen(row.uid)}>
              <Brand id={brandKey(row.uid)??brandKey(row.family)??'devin'} size={20}/>
              <span>{row.uid}</span>
              {delta.has(row.uid)&&<Dot tone="blue"/>}
              <span className={'pvPrice '+row.tier}>{prices[row.tier]}</span>
              <ChevronRight size={14}/>
            </button>)}
          </div>
          <div className="pvPager">
            <span role="status">{start+1}–{formatNum(start+visible.length)} of {formatNum(found.length)}</span>
            {found.length>PAGE_SIZE&&<div>
              <IconButton text="Previous model page" icon={ChevronLeft} disabled={current===0} run={()=>setPage(current-1)}/>
              <IconButton text="Next model page" icon={ChevronRight} disabled={start+visible.length===found.length} run={()=>setPage(current+1)}/>
            </div>}
          </div>
        </div>
        <Variant key={pick.uid} model={pick} devin={devin} onCopy={onCopy} scope={scope}
          now={now} change={delta.get(pick.uid)}/>
      </div>}
    </div>
    <p className="caption">Choosing one here changes no agent.
      {delta.size>0?' A blue dot marks what is new or has another price since the last check.':''}
      {devin.other>0?' '+formatNum(devin.other)+' more have a name that cannot be shown.':''}</p>
  </section>
}

const cloudStatus:Record<Cloud['state'],string> = {
  ok:'Answered', missing:'No key', unauthorized:'Key refused',
  forbidden:'Access refused', rate_limited:'Asked too often', failed:'Check failed',
  timeout:'No answer in time', invalid_response:'Answer not readable', offline:'No connection',
}

function GrokAccess({scope,grok,cloud,now,allIn,busy,onCloud,onSettings,onGrok}:Pick<Props,'allIn'|'busy'|'onCloud'|'onSettings'|'onGrok'>&{
  scope:Scope;grok?:Grok|null;cloud?:Cloud|null;now:number
}) {
  const here=scope.host===local
  const key=scope.report.settings.grok_build.configured
  const cli=grok?.cli==='ok'?'Installed':grok?.cli==='timeout'?'No answer in time':grok?pretty(grok.cli):'Unknown'
  return <section>
    <div className="pvHead"><h2><Brand id="grok" size={24}/>Grok Build</h2>
      <Workers scope={scope} groups={['grok']}/>
    </div>
    <div className="pvLines">
      <div className="pvLine">
        <div className="pvTitle"><Monitor size={17}/><div><strong>Command line</strong>
          <small>{cli}{grok?.cli_version?' '+grok.cli_version:''}</small></div></div>
        {here&&onGrok&&<button className="link" onClick={onGrok}>Show weekly usage</button>}
      </div>
      {here?<div className="pvLine">
        <div className="pvTitle"><KeyRound size={17}/><div><strong>Build Cloud</strong>
          <small>{key?'Key found':'No key'}</small></div></div>
        <div className="pvMeta">
          <b>{cloud?cloudStatus[cloud.state]:'Not checked'}</b>
          {cloud&&<Seen at={cloud.observed_at} now={now}/>}
          <p>{!allIn?'Asking the cloud needs all-in.':key?'A check shows what the key may use, not what it costs.':'It needs a key of its own on this computer.'}</p>
        </div>
        {allIn?<button className="btn" disabled={busy||!key} onClick={onCloud}
          title="Asks Build Cloud and each tool for their models. No model runs.">
          <RefreshCw size={13}/>Check cloud
        </button>:<button className="link" disabled={busy} onClick={onSettings}>Review access</button>}
        {cloud?.state==='ok'&&<div className="pvCloud">
          {cloud.models.length?cloud.models.map((id,i)=><code key={id+'-'+i}>{id}</code>):'No cloud models returned'}
        </div>}
      </div>:<p className="caption">Build Cloud is only asked from this computer.</p>}
    </div>
  </section>
}

/** Whose sessions on their own computers this pool can start. Reading it starts none. */
function Sessions({sessions,onCopy}:{sessions:NonNullable<ProviderReport['sessions']>;onCopy:Props['onCopy']}) {
  const [copied,setCopied]=useState<boolean|null>(null),order=Object.keys(routes)
  return <section aria-label="Cloud sessions">
    <div className="pvHead"><h2>Cloud sessions</h2>
      <button type="button" className="link" title={'Copy '+HOSTED} onClick={async()=>setCopied(await copyText(HOSTED,onCopy))}>
        {copied?<Check size={16}/>:<Copy size={16}/>}Copy link to the setup
      </button></div>
    <p className="caption" role="status">{copied===false?'Select and copy it yourself: '+HOSTED:'They run on computers of the maker, also while yours are off.'}</p>
    <ul className="pvSessions">{Object.entries(sessions).sort(([,a],[,b])=>order.indexOf(a)-order.indexOf(b)).map(([id,state])=>{
      const [tone,says]=routes[state]
      return <li key={id}><span className="inlineName"><Brand id={id} size={20}/><b>{pretty(ownName(id))}</b></span>
        <span className={'status '+tone}><Dot tone={tone}/>{says}</span></li>
    })}</ul>
  </section>
}

export function Providers({data,snapshot,busy,onCloud,onWorker,onCopy,allIn,onSettings,onGrok}:Props) {
  const [selected,setSelected]=useLasting('providers.host',local)
  const hosts=Object.keys(data?.machines??{}).sort((a,b)=>a===local?-1:b===local?1:a.localeCompare(b))
  const host=hosts.includes(selected)?selected:hosts[0]
  const current=data?.machines[host]
  const failed=current&&'scan_failed' in current
  const machine=current&&!('scan_failed' in current)?current:null
  const scope=data&&Object.values(data.machines).some(Boolean)?{host,snapshot,report:data,onWorker}:null
  const now=Math.max(snapshot.as_of,data?.as_of??0,Math.floor(Date.now()/1000))
  const used=(id:string)=>[...Object.values(snapshot.workers),...Object.values(snapshot.disabled_workers)].some(w=>w.provider===id)
  return <div className="pvPanel">
    {scope&&<div className="pvToolbar">
      <label className="pvHost">
        {host===local?<Monitor size={16}/>:<Network size={16}/>}
        <select aria-label="Computer" value={host} title={hostName(host)} onChange={e=>setSelected(e.currentTarget.value)}>
          {hosts.map(id=><option value={id} key={id}>{hostName(id)}</option>)}
        </select>
      </label>
      {machine&&<Seen at={machine.observed_at} now={now}/>}
    </div>}
    {!scope?<Empty icon={Monitor} title={busy?'Checking…':'No models were read yet'}
      body="Check models asks each tool on your computers what it offers, and at what price."/>:<>
      {machine?.devin?<DevinCatalog key={[scope.report.pool_sha256,host,machine.devin.plan].join(':')}
        devin={machine.devin} scope={scope} onCopy={onCopy} now={now}/>:(!machine||used('devin'))&&
        <div className="pvMissing" role="status">
          {failed?<CircleAlert size={17}/>:<Brand id="devin" size={20}/>}
          <div><strong>{failed?'The check failed':!machine?'Not checked yet':'Devin did not answer'}</strong>
            <p>{failed?'Make sure that this computer answers, then try again.':!machine?'Check models asks the tools there what they offer.':
              'Make sure that it is installed and signed in there, then try again.'}</p>
          </div>
        </div>}
      {(used('grok')||machine?.grok)&&<GrokAccess scope={scope} grok={machine?.grok} cloud={machine?.cloud} now={now}
        busy={busy} onCloud={onCloud} allIn={allIn} onSettings={onSettings} onGrok={onGrok}/>}
    </>}
    {data?.sessions&&<Sessions sessions={data.sessions} onCopy={onCopy}/>}
  </div>
}
