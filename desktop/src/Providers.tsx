import { useEffect, useMemo, useRef, useState } from 'react'
import {
  ArrowUpRight, Check, ChevronLeft, ChevronRight, CircleAlert, Copy, KeyRound,
  Monitor, Network, RefreshCw, Search, Settings2, X,
} from 'lucide-react'
import { Brand, brandKey } from './brands'
import { absolute, elapsed, formatNum, percent, pretty, readingNote, until, usedPercent } from './model'
import type { Reading, Snapshot } from './types'
import { Dot, Empty, IconButton, MetricBar, WorkerLabel } from './ui'
import './providers.css'

const prices = {free:'Free',low:'Low',medium:'Medium',high:'High',unknown:'Unknown'} as const
type Tier = keyof typeof prices
const tiers = Object.keys(prices) as Tier[]
type Family = {id:string; tiers:Partial<Record<Tier,string[]>>}
type Devin = {version:number; observed_at:number; plan:string; families:Family[]; other:number}
type Grok = {
  version:number; observed_at:number; cli:'ok'|'missing'|'unsupported'|'failed'
  cli_version:string|null; usage:'offline'|'missing'|'unsupported'|'failed'|'unrecognized'
  used_percent:number|null; reset_at:number|null; cloud_key:boolean; billing:'unknown'
}
type Cloud = {
  version:number; observed_at:number; cloud_key:boolean
  state:'ok'|'missing'|'unauthorized'|'forbidden'|'rate_limited'|'failed'
  models:string[]; billing:'unknown'
}
type Catalog = {version:number; observed_at:number; devin:Devin|null; grok:Grok|null; cloud:Cloud|null}
type Account = {
  billing:string; slots:number; active:number; spent:number; limit:number
  workers:Record<string,{enabled:boolean;host:string;model:string|null;windows:string[];included_only:boolean}>
  windows:Record<string,Reading>
}
type Key = {configured:boolean}
export type ProviderReport = {
  version:number; as_of:number; pool_sha256:string
  machines:Record<string,Catalog|{scan_failed:true}|null>
  accounts:Record<string,Account>
  settings:{openai:Key&{scoped:boolean};anthropic:Key&{scoped:boolean};glm:Key;grok_build:Key}
}
type Props = {
  data:ProviderReport|null; snapshot:Snapshot; busy:boolean; allIn:boolean
  onRefresh:(cloud:boolean)=>void; onWorker:(id:string)=>void; onSettings:()=>void
  onCopy?:(text:string)=>Promise<boolean>
  onGrok?:()=>void
}
type Model = {uid:string; family:string; tier:Tier}
type Scope = Pick<Props,'snapshot'|'onWorker'> & {report:ProviderReport; host:string}
const PAGE_SIZE = 30
const local = 'local'
const hostName = (host:string) => host===local?'This computer':host

function Seen({at,now}:{at:number;now:number}) {
  return <span title={absolute(at)} className="pvSeen">{at>now+120?'Check clock':elapsed(at,now)}</span>
}

function Workers({scope,groups}:{scope:Scope;groups:string[]}) {
  const {host,report,snapshot,onWorker}=scope
  const routes=groups.flatMap(group=>Object.entries(report.accounts[group]?.workers??{}))
    .filter(([,route])=>route.host===host)
  const active=routes.filter(([id,route])=>route.enabled&&Object.hasOwn(snapshot.workers,id)
    &&(snapshot.workers[id].peer??local)===host)
  if(!active.length)return <span className="pvSeen">{routes.some(([,r])=>r.enabled)?'Worker unavailable':routes.length?'Worker disabled':'No worker'}</span>
  return <div className="pvWorkers">{active.map(([id,r])=>
    <button type="button" className="link" key={id} onClick={()=>onWorker(id)}
      title={r.model?'Qualified model · '+r.model:'View worker '+id}>
      <WorkerLabel id={id}/><ArrowUpRight size={13}/>
    </button>)}</div>
}

function Meter({reading,label,now}:{reading?:Reading;label:string;now:number}) {
  if(!reading)return <span className="pvSeen">{label} · Untracked</span>
  const value=usedPercent(reading,now)
  const end=reading.reset_at??reading.expires_at
  const when=end&&value!=null?(reading.reset_at?'Resets in ':'Expires in ')+until(end,now):readingNote(reading,now)
  return <div className="pvMeter" title={end?absolute(end):undefined}>
    <div><span>{label}</span><strong>{value==null?'—':percent(value)+' used'}</strong></div>
    <MetricBar value={value}/><small>{when}</small>
  </div>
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
    ' --all-in --connect devin --devin-workspace "TRUSTED_EMPTY_FOLDER" --follow-models --devin-preview '+uid
  return <div className="pvPreview">
    <strong>Free in Devin CLI · {absolute(devin.observed_at)}</strong>
    {recent?<><p>Replace TRUSTED_EMPTY_FOLDER with a trusted absolute path. The setup pins this UID for a separate qualification.</p>
      {host!==local&&<p>This offer was observed on {host}. The local CLI must also list the exact UID as Free.</p>}
      <button type="button" className="link" onClick={async()=>setCopied(await copyText(command,onCopy))}>
        {copied?<Check size={14}/>:<Copy size={14}/>}Copy preview command
      </button>
      {copied!==null&&<small role="status">{copied?'Setup copied. No work started.':'Select and copy the command below.'}</small>}
      {copied===false&&<code>{command}</code>}
    </>:<p>Refresh catalogs for a current preview command.</p>}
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
  const note = tier==='unknown'?'Price unavailable. Check this UID in Devin before choosing it.':
    tier!=='free'?'Metered on Devin. Check quota and on-demand settings before enabling this UID.':
    !['max','pro','team','teams'].includes(devin.plan)?'Free in the catalog. This plan cannot confirm included SWE access.':
    swe?'Spool rechecks the plan and exact SWE variant before every included dispatch.':
    'Catalog prices can change. A preview checks for Free before every prompt.'
  const active = ['devin-included','devin'].some(g=>Object.values(scope.report.accounts[g]?.workers??{})
    .some(r=>r.enabled&&r.host===scope.host&&r.model===uid))
  return <aside className="pvVariant" aria-label="Selected Devin model">
    <div className="pvVariantHead">
      <Brand id={brandKey(family)??brandKey(uid)??'devin'} size={25}/>
      <div><small>Devin family</small><strong>{family}</strong></div>
      <span className={'pvPrice '+tier}>{prices[tier]}</span>
    </div>
    <div className="pvCopy">
      <label>Model UID<input value={uid} ref={uidText} readOnly onFocus={e=>e.target.select()}/></label>
      <button type="button" className="btn" onClick={copy} aria-label="Copy model UID">
        {copied==='success'?<Check size={14}/>:<Copy size={14}/>}{copied==='success'?'Copied':'Copy UID'}
      </button>
    </div>
    <span className="pvFeedback" role="status">{copied==='manual'?'Select the UID and copy it manually.':copied==='success'?'UID copied. Worker settings are unchanged.':''}</span>
    {active&&<span className="status good"><Dot tone="good"/>Qualified on this machine</span>}
    {change&&<small className="blue">{change}</small>}
    <p>{note}</p>
    {!swe&&tier==='free'&&<PreviewCommand key={devin.observed_at}
      uid={uid} host={scope.host} devin={devin} onCopy={onCopy} now={now}/>}
    {brandKey(uid)==='zai'&&<p>This model uses Devin. GLM Lite has a separate Coding Plan key.</p>}
    <div className="pvWorkerLine"><span>Devin route</span><Workers scope={scope} groups={['devin','devin-included']}/></div>
  </aside>
}

function DevinCatalog({devin,scope,onCopy,now}:{devin:Devin;scope:Scope;onCopy:Props['onCopy'];now:number}) {
  const [query,setQuery]=useState('')
  const [cost,setCost]=useState<Tier|'changes'|''>('')
  const [family,setFamily]=useState('')
  const [chosen,setChosen]=useState('')
  const [page,setPage]=useState(0)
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
        if(!tier)next.set(row.uid,'Added to this catalog since '+at)
        else if(tier!==row.tier)next.set(row.uid,'Previously '+prices[tier].toLowerCase()+' on '+at)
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
      <h2><Brand id="devin" size={25}/>Devin CLI <span>{devin.plan==='unknown'?'Plan unknown':pretty(devin.plan)}</span></h2>
      <div className="pvByline">{formatNum(rows.length)} models · {formatNum(devin.families.length)} families
        <Seen at={devin.observed_at} now={now}/>
      </div>
    </div>
    <div className="pvCatalog">
      <div className="pvFilters">
        <label className="pvSearch">
          <Search size={15}/><input type="search" aria-label="Search Devin models" placeholder="Search models or UIDs" value={query}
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
      {!pick?<Empty title="No matching models" body="Try a different search or cost tier.">
        <button className="btn" onClick={reset}>Clear filters</button>
      </Empty>:<div className="pvSplit">
        <div className="pvIndex">
          <div ref={list} className="pvRows" role="group" aria-label="Devin model variants">
            {visible.map(row=><button type="button" key={row.uid} title={row.uid} aria-pressed={pick.uid===row.uid}
              onClick={()=>setChosen(row.uid)}>
              <Brand id={brandKey(row.uid)??brandKey(row.family)??'devin'} size={21}/>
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
    <p className="caption">Selecting a model leaves the worker unchanged.
      {delta.size>0?' Blue dots mark added UIDs or price changes since the previous check in this view.':''}
      {devin.other>0?' '+formatNum(devin.other)+' variants hidden because their identifiers could not be displayed.':''}</p>
  </section>
}

const cloudStatus:Record<Cloud['state'],string> = {
  ok:'Catalog available', missing:'No Build key', unauthorized:'Key rejected',
  forbidden:'Access denied', rate_limited:'Rate limited', failed:'Check failed',
}

function GrokAccess({scope,grok,cloud,now,allIn,busy,onRefresh,onSettings,onGrok}:Pick<Props,'allIn'|'busy'|'onRefresh'|'onSettings'|'onGrok'>&{
  scope:Scope;grok?:Grok|null;cloud?:Cloud|null;now:number
}) {
  const here=scope.host===local
  const key=scope.report.settings.grok_build.configured
  const cli=grok?.cli==='ok'?'Installed':grok?pretty(grok.cli):'Unknown'
  return <section>
    <div className="pvHead"><h2><Brand id="grok" size={24}/>Grok Build</h2>
      <Workers scope={scope} groups={['grok']}/>
    </div>
    <div className="pvLines">
      <div className="pvLine">
        <div className="pvTitle"><Monitor size={17}/><div><strong>Terminal CLI</strong>
          <small>{cli}{grok?.cli_version?' · '+grok.cli_version:''}</small></div></div>
        <div className="pvMeta">
          <b>Usage command · {grok?pretty(grok.usage):'Unknown'}</b>
          {here&&onGrok?<button className="link" onClick={onGrok}>Review weekly usage</button>:
            <p>Weekly usage comes from the account meter.</p>}
        </div>
        {grok&&<Seen at={grok.observed_at} now={now}/>}
      </div>
      {here?<div className="pvLine">
        <div className="pvTitle"><KeyRound size={17}/><div><strong>Build Cloud</strong>
          <small>{key?'Build key present':'No Build key detected'}</small></div></div>
        <div className="pvMeta">
          <b>{cloud?cloudStatus[cloud.state]:'Catalog not checked'}</b>
          {cloud&&<Seen at={cloud.observed_at} now={now}/>}
          <p>{!allIn?'Cloud discovery needs all-in access.':key?'Checks model access only. Billing remains unknown.':'The coordinator needs a dedicated Build key.'}</p>
        </div>
        {allIn?<button className="btn" disabled={busy||!key} onClick={()=>onRefresh(true)}
          title="Read the Build Cloud model list and refresh CLI catalogs. Starts no agent.">
          <RefreshCw size={13}/>Check cloud
        </button>:<button className="link" disabled={busy} onClick={onSettings}><Settings2 size={14}/>Access settings</button>}
        {cloud?.state==='ok'&&<div className="pvCloud">
          {cloud.models.length?cloud.models.map((id,i)=><code key={id+'-'+i}>{id}</code>):'No cloud models returned'}
        </div>}
      </div>:<p className="caption">Build Cloud discovery runs on the coordinator. Select This computer to check its catalog.</p>}
    </div>
  </section>
}

function Coordinator({scope,now}:{scope:Scope;now:number}) {
  const {report,snapshot}=scope
  const shared=[
    {id:'glm',title:'GLM Lite',detail:'Coding Plan',windows:[['glm-short','5 hours'],['glm-week','Weekly']]},
    {id:'openai',title:'OpenAI',detail:'Organization grant',windows:[['openai-grant','Credits']]},
    {id:'anthropic',title:'Anthropic',detail:'Workspace grant',windows:[['anthropic-grant','Credits']]},
  ] as const
  return <section>
    <div className="pvHead"><h2>Coding plan and credits</h2><small>Coordinator settings</small></div>
    <div className="pvLines">{shared.map(item=>{
      const config=report.settings[item.id]
      const label=item.id==='openai'?'Organization':'Workspace'
      return <div className="pvLine pvAccount" key={item.id}>
        <div className="pvTitle"><Brand id={item.id} size={23}/><div><strong>{item.title}</strong><small>{item.detail}</small></div></div>
        <div className="pvFlags">
          <span><Dot tone={config.configured?'good':'dim'}/>{config.configured?'Key present':'No key'}</span>
          {'scoped' in config&&<span><Dot tone={config.scoped?'good':'dim'}/>{label}{config.scoped?' set':' unset'}</span>}
        </div>
        <div className="pvMeters">{item.windows.map(([id,title])=><Meter key={id} label={title} now={now}
          reading={snapshot.as_of>=report.as_of?snapshot.windows[id]:report.accounts[item.id]?.windows[id]??snapshot.windows[id]}/>)}</div>
        <Workers groups={[item.id]} scope={scope}/>
      </div>
    })}</div>
    <p className="caption">Key and scope indicators show local settings only. Verify billing coverage with the provider before running jobs.</p>
  </section>
}

export function Providers({data,snapshot,busy,onRefresh,onWorker,onCopy,allIn,onSettings,onGrok}:Props) {
  const report=data?.pool_sha256===snapshot.pool_sha256?data:null
  const [selected,setSelected]=useState(local)
  const hosts=Object.keys(report?.machines??{}).sort((a,b)=>a===local?-1:b===local?1:a.localeCompare(b))
  const host=hosts.includes(selected)?selected:hosts[0]
  const current=report?.machines[host]
  const failed=current&&'scan_failed' in current
  const machine=current&&!('scan_failed' in current)?current:null
  const scope=report&&host?{host,snapshot,report,onWorker}:null
  const now=Math.max(snapshot.as_of,report?.as_of??0,Math.floor(Date.now()/1000))
  return <div className="pvPanel">
    <div className="pvToolbar">
      {scope?<label className="pvHost">
        {host===local?<Monitor size={16}/>:<Network size={16}/>}
        <select aria-label="Provider machine" value={host} title={hostName(host)} onChange={e=>setSelected(e.currentTarget.value)}>
          {hosts.map(id=><option value={id} key={id}>{hostName(id)}</option>)}
        </select>
      </label>:<h2>Provider catalogs</h2>}
      {machine&&<Seen at={machine.observed_at} now={now}/>}
      <div className="pvActions">
        <IconButton text="Provider settings" icon={Settings2} run={onSettings}/>
        <button className="btn" disabled={busy} aria-busy={busy} aria-label="Refresh catalogs"
          title="Check CLI metadata across enabled machines. Starts no model turn." onClick={()=>onRefresh(false)}>
          <RefreshCw size={14} className={busy?'spin':''}/>{busy?'Checking…':'Refresh catalogs'}
        </button>
      </div>
    </div>
    {!scope?<Empty icon={Monitor} title={busy?'Reading catalogs…':data&&!report?'The pool changed':'Check your providers'}
      body="Refresh catalogs to read model tiers and CLI capabilities across this factory."/>:<>
      {machine?.devin?<DevinCatalog key={[scope.report.pool_sha256,host,machine.devin.plan].join(':')}
        devin={machine.devin} scope={scope} onCopy={onCopy} now={now}/>:
        <div className="pvMissing" role="status">
          {failed?<CircleAlert size={17}/>:<Brand id="devin" size={23}/>}
          <div><strong>{failed?'Machine check failed':!machine?'No catalog for this machine':'Devin catalog unavailable'}</strong>
            <p>{failed?'Check the connection and try refreshing.':!machine?'Refresh catalogs to read model tiers and CLI capabilities.':
              'Check the Devin CLI installation and sign-in on this machine, then refresh.'}</p>
          </div>
        </div>}
      <GrokAccess scope={scope} grok={machine?.grok} cloud={machine?.cloud} now={now}
        busy={busy} onRefresh={onRefresh} allIn={allIn} onSettings={onSettings} onGrok={onGrok}/>
      {host===local&&<Coordinator scope={scope} now={now}/>}
    </>}
  </div>
}
