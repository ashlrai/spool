import { useEffect, useLayoutEffect, useMemo, useRef, useState } from 'react'
import { Cable, ChevronDown, ChevronRight, CircleAlert, CodeXml, Download, Layers3, Plug, Puzzle, RefreshCw, Search, X, type LucideIcon } from 'lucide-react'
import { useLasting } from './lasting'
import { Brand, brandKey } from './brands'
import { Joins } from './Joins'
import { hostName, nameOf } from './names'
import { readable } from './MacAccess'
import { absolute, count, elapsed, pretty, ownName } from './model'
import { Providers, type ProviderReport } from './Providers'
import type { Snapshot } from './types'
import { Detail, Dot, Empty, Host, IconButton, State, WorkerLabel, openDialog } from './ui'
import { useReport } from './useReport'
import type { App } from './useSpool'
import { AccessMatrix, signInsAnswer, type AccessReport } from './AccessMatrix'

type SourceId = 'codex_apps' | 'codex_mcp' | 'codex_plugins' | 'claude_plugins' | 'node_sdks' | 'python_sdks'
type Item = {
  id:string; enabled:boolean|null; callable:boolean|null; reachable:boolean|null
  auth:'unknown'|'signed_in'|'signed_out'; tools:number|null
}
type Source = {state:'ok'|'failed'|'missing'|'offline'|'unsupported'; items:Item[]; other:number}
type Inventory = {version:number; observed_at:number; refresh:boolean; sources:Record<SourceId,Source>}
type Software = {version:number; platform:string; observed_at:number; tools:Record<string,unknown>}
type Machine = {
  connectors:Inventory|null; scan_failed:boolean
  software:Software|{scan_failed:true; previous?:Software|null}|null
}
export type ConnectionReport = {
  version:number; as_of:number; pool_sha256:string
  machines:Record<string,Machine>
}
type Props = {
  data:ConnectionReport|null; snapshot:Snapshot; busy:boolean; onRefresh:()=>void
  onWorker:(id:string)=>void; onUpdates:()=>void
}

const groups = {
  app: 'Apps', plugin: 'Plugins', mcp: 'MCP servers', sdk: 'SDKs',
}
type Kind = keyof typeof groups
const symbols:Record<Kind,LucideIcon> = {
  app:Layers3, plugin:Puzzle, mcp:Cable, sdk:CodeXml,
}
const origins:Record<SourceId, {title:string; kind:Kind; provider:string}> = {
  codex_apps: {title:'Codex app',kind:'app',provider:'codex'},
  codex_plugins: {title:'Codex plugin',kind:'plugin',provider:'codex'},
  claude_plugins: {title:'Claude plugin',kind:'plugin',provider:'claude'},
  codex_mcp: {title:'Codex MCP',kind:'mcp',provider:'codex'},
  python_sdks: {title:'Python SDK',kind:'sdk',provider:'python'},
  node_sdks: {title:'Node.js SDK',kind:'sdk',provider:'nodejs'},
}
const sourceIds = Object.keys(origins) as SourceId[]
const fallback = (value:boolean|null) => value==null ? 'Unknown' : value ? 'Yes' : 'No'

type Signal = {label:string; tone:string; attention?:boolean}
type Entry = {
  key:string; host:string; id:string; kind:Kind; name:string; origin:string; provider?:string
  mark:string; signal:Signal; observed:number; failed:boolean; old:boolean; untimed:boolean; note?:string
  item:Item
}
type Node = {
  host:string; entries:Entry[]; connectors:Inventory|null; issues:string[]; hidden:number; old:boolean; untimed:boolean
}

function signal(item:Item):Signal {
  if(item.enabled===false)return {label:'Disabled',tone:'dim'}
  if(item.auth==='signed_out')return {label:'Signed out',tone:'warn',attention:true}
  if(item.callable===true)return {label:'Ready',tone:'good'}
  if(item.callable===false)return {label:'Not ready',tone:'warn',attention:true}
  if(item.reachable===true)return {label:'Connected',tone:'good'}
  if(item.reachable===false)return {label:'Unreachable',tone:'bad',attention:true}
  if(item.enabled===true)return {label:'Enabled',tone:'blue'}
  if(item.auth==='signed_in')return {label:'Signed in',tone:'blue'}
  return {label:'Installed',tone:'dim'}
}
// What worked then does not show that it works now. A fault stays until a check clears it.
const past=(found:Signal):Signal=>found.attention?found:{...found,tone:'dim'}

// The map calls a reading stale after a day, too.
const lasts=86400

// Keep evidence attached to the exact source and computer. Installing a
// plugin in two agents is two observations, even if the label is identical.
// Program versions live on Updates, which already compares them with the newest release.
function inventory(data:ConnectionReport,now:number):Node[] {
  const hosts=Object.keys(data.machines).sort((a,b)=>Number(b==='local')-Number(a==='local')||a.localeCompare(b))
  return hosts.map(host=>{
    const {connectors,scan_failed}=data.machines[host]
    const entries:Entry[]=[], issues:string[]=[]
    if(scan_failed)issues.push(connectors?'The last check failed. This is an older reading.':'The check failed.')
    let hidden=0
    // A computer that lists nothing has a reading of an age, too.
    // A time that is missing or still to come says nothing about how old a reading is.
    const untimed=!!connectors&&!(Number.isFinite(connectors.observed_at)&&connectors.observed_at<=now)
    const old=scan_failed||untimed||!!connectors&&now-connectors.observed_at>=lasts
    for(const source of sourceIds) {
      const summary=connectors?.sources[source], {title,kind,provider}=origins[source]
      if(!summary)continue
      if(summary.state!=='ok') {
        // A program that is not installed has nothing to list. That is no fault.
        const message={failed:'could not be read',missing:'',offline:'was not read',unsupported:'this version cannot list them'}[summary.state]
        if(message)issues.push(title+': '+message+'.')
        continue
      }
      hidden+=summary.other
      for(const item of summary.items)entries.push({
        key:[host,source,item.id].join('/'), id:item.id, host, kind, origin:title, provider, item,
        name:nameOf(item.id),mark:item.id, signal:old?past(signal(item)):signal(item), observed:connectors!.observed_at, failed:scan_failed, old, untimed,
        note:item.tools==null?undefined:count(item.tools,'tool'),
      })
    }
    return {host,entries,connectors,issues,hidden,old,untimed}
  })
}

const statuses={
  all:'Any state', attention:'Needs attention', disabled:'Disabled',
}
type Filters = {host:string; status:keyof typeof statuses; query:string}
const initial:Filters={host:'',status:'all',query:''}
const perPage=50

function matches(row:Entry,{host,status,query}:Filters) {
  if(host&&host!==row.host)return false
  const catalog=[row.id,row.name,row.host,hostName(row.host),row.origin,row.signal.label,row.provider,row.note,
    groups[row.kind]].join(' ').toLowerCase()
  if(!query.toLowerCase().trim().split(/\s+/).every(word=>catalog.includes(word)))return false
  switch(status) {
    case 'attention': return !!row.signal.attention
    case 'disabled': return row.item.enabled===false
    default: return true
  }
}
/** A tool that says the same on several computers is one line. */
function lines(rows:Entry[]) {
  const same=new Map<string,Entry[]>()
  for(const row of rows) {
    const key=[row.origin,row.id,row.signal.label,row.old,row.untimed,row.item.tools].join('/')
    same.set(key,[...same.get(key)??[],row])
  }
  return [...same.values()]
}
// What a check does on the computers, wherever somebody can ask for one.
const starts='A check can start the MCP servers you have set up.'

/** What the list leaves out, and why. */
function Unread({nodes}:{nodes:Node[]}) {
  const gaps=nodes.map(({host,connectors,issues,hidden})=>({host,hidden,
    issues:connectors||issues.length?issues:['Not checked yet.']})).filter(gap=>gap.issues.length||gap.hidden)
  if(!gaps.length)return null
  const failed=gaps.some(gap=>gap.issues.length)
  return <details className="cnUnread">
    <summary className={failed?'warn':''}>
      {failed&&<CircleAlert size={14}/>}
      {failed?'Not everything was read':gaps.reduce((sum,gap)=>sum+gap.hidden,0)+' with an unknown name'}
      <ChevronDown size={14}/>
    </summary>
    <dl>{gaps.map(gap=><div key={gap.host}>
      <dt>{hostName(gap.host)}</dt>
      <dd>{[...gap.issues,...gap.hidden?[gap.hidden+' more that Spool does not know. It keeps only their number.']:[]].join(' ')}</dd>
    </div>)}</dl>
  </details>
}

function ProductMark({row,size=20}:{row:Entry;size?:number}) {
  const Icon=symbols[row.kind],mark=brandKey(row.mark)
  return mark?<Brand id={mark} size={size}/>:<Icon size={size} aria-hidden/>
}

function Result({row}:{row:Entry}) {
  return <span className={'status '+row.signal.tone}><Dot tone={row.signal.tone}/>{row.signal.label}</span>
}

function Listings({nodes,snapshot,found,filtered,onWorker}:Pick<Props,'snapshot'|'onWorker'> & {
  nodes:Node[]; found:Entry[][]; filtered:boolean
}) {
  const [limit,setLimit]=useLasting('connections.limit',perPage)
  const [selected,setSelected]=useState<string|null>(null)
  const rows=useMemo(()=>nodes.flatMap(n=>n.entries),[nodes])
  const current=selected?rows.find(row=>row.key===selected):null
  // A removed integration must not reopen its dialog when a later report brings it back.
  useEffect(()=>{if(selected&&!current)setSelected(null)},[selected,current])
  const many=nodes.length>1
  // What needs somebody stands first, and never behind "Show more".
  const waits=found.filter(([row])=>row.signal.attention), rest=found.filter(([row])=>!row.signal.attention)
  const list=(title:string,all:Entry[][])=>all.length>0&&<section aria-label={title}>
    <div className="sectionHead"><h2>{title}</h2></div>
    {all.map(line=>{
      const [row]=line, where=line.map(one=>hostName(one.host)).join(', ')
      return <button key={row.key} className={'cnEntry'+(many?'':' cnOne')} onClick={()=>setSelected(row.key)} aria-haspopup="dialog">
        <ProductMark row={row}/>
        <span className="cnTitle"><strong title={row.name}>{row.name}</strong>{row.note&&<small>{row.note}</small>}</span>
        <span className="cnOrigin">{row.origin}</span>
        {many&&<span className="cnLocation" title={where}>{line.length>1&&line.length===nodes.length?'All computers':where}</span>}
        <span className="cnSignal"><Result row={row}/>{row.old&&<small>{row.untimed?'Time not trusted':'Older reading'}</small>}</span>
        <ChevronRight className="cnChevron" size={16}/>
      </button>
    })}
  </section>
  return <>
    {list('Needs you',waits)}
    {list(waits.length?'Everything else':'Tools',rest.slice(0,limit))}
    {rest.length>limit&&<button className="link cnMore" onClick={()=>setLimit(n=>n+perPage)}>
      Show {Math.min(rest.length-limit,perPage)} more<ChevronDown size={14}/>
    </button>}
    {!found.length&&<Empty icon={Plug} title={filtered?'No tool matches':'No tools here'}
      body={filtered?'Try another word, computer or state.':'Nothing Spool knows is installed on these computers.'}/>}
    {current&&<Inspector row={current} rows={rows} snapshot={snapshot} select={setSelected}
      close={()=>setSelected(null)} onWorker={onWorker}/>}
  </>
}

function Evidence({row}:{row:Entry}) {
  const {item,kind}=row
  return <>
    {kind!=='sdk'&&<Detail label="Enabled">{fallback(item.enabled)}</Detail>}
    {kind==='app'&&<Detail label="Ready">{fallback(item.callable)}</Detail>}
    {kind==='mcp'&&<>
      <Detail label="Reachable">{fallback(item.reachable)}</Detail>
      <Detail label="Tools">{item.tools??'Unknown'}</Detail>
    </>}
    <Detail label="Sign-in">{item.auth==='unknown'?'Unknown':pretty(item.auth)}</Detail>
    <p className="cnExplanation">{kind==='app'
      ?'Ready means that Codex may use at least one of its tools. Each agent has its own permissions.'
      :kind==='mcp'?'The number of tools can be an older one.'
      :kind==='plugin'?'Spool lists plugins and does not run them.'
      :'Its package is in the usual folder. Spool did not load it.'}</p>
  </>
}

type InspectorProps = Pick<Props,'snapshot'|'onWorker'> & {
  row:Entry; rows:Entry[]; select:(key:string)=>void; close:()=>void
}
function Inspector({row,rows,snapshot,select,close,onWorker}:InspectorProps) {
  const dialog=useRef<HTMLDialogElement>(null)
  const body=useRef<HTMLDivElement>(null)
  // Closed while still on the page, so focus returns to the row that opened it.
  useLayoutEffect(()=>openDialog(dialog.current!),[])
  useEffect(()=>{body.current?.scrollTo(0,0);dialog.current?.focus()},[row.key])
  const here=Object.keys(snapshot.workers).filter(id=>(snapshot.workers[id].peer??'local')===row.host)
  const related=rows.filter(other=>other.key!==row.key&&other.id===row.id)
  function leave(action:()=>void){close();action()}
  return <dialog ref={dialog} className="cnSheet" aria-label={row.name+' details'}
    onKeyDown={e=>e.stopPropagation()} onCancel={e=>{e.preventDefault();close()}}
    onClick={e=>{if(e.target===e.currentTarget)close()}}>
    <div className="modalContent">
      <div className="modalTitle"><h2 className="cnSheetTitle"><ProductMark row={row} size={24}/><span>{row.name}</span></h2>
        <IconButton text="Close" icon={X} run={close}/>
      </div>
      <div className="body" ref={body}>
        <div className="between"><Host name={row.host==='local'?null:row.host}/><Result row={row}/></div>
        {row.old&&<p className="hint">{row.failed&&'The last check failed. '}{row.untimed?'The time of this reading is missing or in the future, so it does not show what works now.':
          (row.failed?'':'This was read more than a day ago. ')+'This is an older reading.'}</p>}
        <div>
          <Detail label="Source">{row.origin}</Detail>
          <Detail label="Read">{absolute(Number.isFinite(row.observed)?row.observed:null)}</Detail>
          <Evidence row={row}/>
        </div>
        {here.length>0&&<section className="cnRelated">
          <h3>Agents on this computer</h3>
          <p className="caption">What an agent may use depends on its own settings.</p>
          {here.map(id=><button key={id} onClick={()=>leave(()=>onWorker(id))}>
            <WorkerLabel id={id}/><State id={id} s={snapshot}/>
          </button>)}
        </section>}
        {related.length>0&&<section className="cnRelated">
          <h3>{row.name} elsewhere</h3>
          {related.map(other=><button key={other.key} onClick={()=>select(other.key)}>
            <span>{other.origin}<small>{hostName(other.host)}{other.old&&(other.untimed?', time not trusted':', older reading')}</small></span>
            <Result row={other}/><ChevronRight size={14}/>
          </button>)}
        </section>}
      </div>
    </div>
  </dialog>
}

export function Connections({app,data,snapshot,busy,onRefresh,onWorker,onUpdates}:Props & {app:App}) {
  const [tab,setTab]=useLasting<'tools'|'access'|'models'|'agents'>('connections.tab','tools')
  const [filters,setFilters]=useLasting<Filters>('connections.filters',initial)
  // These two tell their own tools what they offer, and what it costs.
  const makers=['devin','grok'].filter(id=>[...Object.values(snapshot.workers),...Object.values(snapshot.disabled_workers)].some(w=>w.provider===id))
  const lists=useReport<ProviderReport>(app,tab==='models'?{op:'providers',refresh:false}:null)
  const access=useReport<AccessReport>(app,tab==='access'?{op:'accessReport',refresh:false}:null,30000)
  // This computer's clock. A time that a report gives must not move it.
  // app.now is up to ten seconds behind, which would put a new reading in the future.
  const now=Math.floor(Date.now()/1000)
  const nodes=useMemo(()=>data?inventory(data,now):[],[data,now])
  const read=nodes.some(n=>n.connectors||n.issues.length), tools=tab==='tools', join=tab==='agents'
  const all=nodes.flatMap(n=>n.entries), waits=lines(all.filter(row=>row.signal.attention)).length
  // The oldest reading, so that no computer looks newer than it is.
  const answered=nodes.filter(n=>n.connectors)
  const since=answered.length&&!answered.some(n=>n.untimed)?Math.min(...answered.map(n=>n.connectors!.observed_at)):0
  const outdated=answered.every(n=>n.old)
  const incomplete=nodes.some(n=>!n.connectors||n.old||n.issues.length>0)
  const change=(update:Partial<Filters>)=>setFilters(f=>({...f,...update}))
  const filtered=!!(filters.host||filters.query||filters.status!=='all'), found=lines(all.filter(row=>matches(row,filters)))
  const check=(name:string,busy:boolean,run:()=>void,title:string)=><button className="btn" onClick={run} disabled={busy} aria-busy={busy} title={title}>
    <RefreshCw size={16} className={busy?'spin':''}/>{busy?'Checking…':name}</button>
  const signIns=tab==='access'&&signInsAnswer(app,access.data,!!access.error)
  return <div className="view connections">
    <h1>Connections</h1>
    <div className="intro">
      {tools?read&&<div>
        <p className="lead">{waits?count(waits,'tool')+(waits===1?' needs you':' need you'):outdated?'No current tool reading':incomplete?'No known tool needs you; readings incomplete':'No tool needs you'}</p>
        <p>{count(lines(all).length,'tool')}{nodes.length>1&&' on '+nodes.length+' computers'}{since>0&&<>, <span title={absolute(since)}>read {elapsed(since,now)}</span></>}. {starts}</p>
        <Unread nodes={nodes}/>
      </div>:join?<div><p className="lead">Who can join</p><p>Copy the command or the steps. One that is not here can join, too.</p></div>:signIns&&<div><p className="lead">{signIns.lead}</p><p>{signIns.text}</p></div>}
      <div className="cnActions">
        {tools&&<button className="btn" onClick={onUpdates}><Download size={16}/>Updates</button>}
        {tools?check('Check tools',busy,onRefresh,starts):tab==='models'?
          check('Check models',lists.busy,()=>void lists.load({op:'providers',refresh:true,cloud:false}),'Asks which models there are. No model runs.'):
          !join&&check('Check sign-ins',access.busy,()=>void access.load({op:'accessReport',refresh:true}),
            'Antigravity may contact Google to answer. No model runs, and no sign-in leaves its computer.')}
      </div>
    </div>
    <div className="filterRow">
      <div className="segmented" role="group" aria-label="Views of connections">
        <button aria-pressed={tools} onClick={()=>setTab('tools')}>Tools</button>
        <button aria-pressed={tab==='access'} onClick={()=>setTab('access')}>Sign-ins</button>
        {makers.length>0&&<button aria-pressed={tab==='models'} onClick={()=>setTab('models')}>{makers.map(ownName).join(' and ')}</button>}
        <button aria-pressed={join} onClick={()=>setTab('agents')}>Agents</button>
      </div>
      {join&&<><span className="push"/><label className="search"><Search size={16}/>
        <input type="search" placeholder="Filter" aria-label="Filter agents" value={filters.query} onChange={e=>change({query:e.target.value})}/>
      </label></>}
      {tools&&read&&<>
        <span role="status" className="secondary">{filtered&&count(found.length,'result')}</span>
        {filtered&&<button className="link" onClick={()=>setFilters(initial)}>Clear filters</button>}
        <span className="push"/>
        <label className="search"><Search size={16}/>
          <input type="search" placeholder="Filter" aria-label="Filter tools" value={filters.query} onChange={e=>change({query:e.target.value})}/>
        </label>
        {nodes.length>1&&<select aria-label="Computer" value={filters.host} onChange={e=>change({host:e.target.value})}>
          <option value="">Any computer</option>
          {nodes.map(({host})=><option key={host} value={host}>{hostName(host)}</option>)}
        </select>}
        <select aria-label="State" value={filters.status} onChange={e=>change({status:e.target.value as Filters['status']})}>
          {Object.entries(statuses).map(([id,label])=><option key={id} value={id}>{label}</option>)}
        </select>
      </>}
    </div>
    {join?<Joins app={app} query={filters.query}/>:tab==='access'?<AccessMatrix app={app} report={access}/>:tab==='models'?<>
      {lists.error&&<div className="fleetError" role="alert">{lists.error}</div>}
      <Providers data={lists.data} snapshot={snapshot} busy={lists.busy} allIn={!!app.session?.access.allIn}
        onCloud={()=>void lists.load({op:'providers',refresh:true,cloud:true})} onWorker={onWorker} onSettings={()=>app.open({type:'access'})}
        onGrok={readable(app).grok?()=>app.navigate('usage','Grok'):undefined} onCopy={app.copy}/>
    </>:
      read?<Listings nodes={nodes} snapshot={snapshot} found={found} filtered={filtered} onWorker={onWorker}/>:
        <Empty icon={Plug} title={busy?'Checking…':'No tools were read yet'} body={'Check tools lists the apps, plugins and MCP servers your agents can use. Program versions are on Updates. '+starts}/>}
  </div>
}
