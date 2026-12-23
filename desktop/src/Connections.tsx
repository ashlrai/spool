import { useEffect, useLayoutEffect, useMemo, useRef, useState } from 'react'
import {
  ArrowUpRight, Cable, ChevronDown, ChevronRight, CircleAlert, CodeXml,
  Download, Layers3, Monitor, Network, Plug, Puzzle, RefreshCw, Search,
  Terminal, X, type LucideIcon,
} from 'lucide-react'
import { useLasting } from './lasting'
import { Brand, brandKey } from './brands'
import { hostName, nameOf } from './names'
import { absolute, elapsed, pretty } from './model'
import type { Snapshot } from './types'
import { Detail, Dot, Empty, Host, IconButton, State, WorkerLabel, openDialog } from './ui'
import { useReport } from './useReport'
import type { App } from './useSpool'
import { AccessMatrix, type AccessReport } from './AccessMatrix'
import { states } from './Updates'

type SourceId = 'codex_apps' | 'codex_mcp' | 'codex_plugins' | 'claude_plugins' | 'node_sdks' | 'python_sdks'
type Item = {
  id:string; enabled:boolean|null; callable:boolean|null; reachable:boolean|null
  auth:'unknown'|'signed_in'|'signed_out'; tools:number|null
}
type Source = {state:'ok'|'failed'|'missing'|'offline'|'unsupported'; items:Item[]; other:number}
type Inventory = {version:number; observed_at:number; refresh:boolean; sources:Record<SourceId,Source>}
type Tool = {
  state:string; current:string|null; available:string|null; observed_at:number
  manager:string; detail:string
}
type Software = {version:number; platform:string; observed_at:number; tools:Record<string,Tool>}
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
  cli: 'Command-line tools', desktop: 'Desktop apps',
}
type Kind = keyof typeof groups
const symbols:Record<Kind,LucideIcon> = {
  app:Layers3, plugin:Puzzle, mcp:Cable, sdk:CodeXml, cli:Terminal, desktop:Monitor,
}
const origins:Record<SourceId, {title:string; kind:Kind; provider:string}> = {
  codex_apps: {title:'Codex app',kind:'app',provider:'codex'},
  codex_plugins: {title:'Codex plugin',kind:'plugin',provider:'codex'},
  claude_plugins: {title:'Claude plugin',kind:'plugin',provider:'claude'},
  codex_mcp: {title:'Codex MCP',kind:'mcp',provider:'codex'},
  python_sdks: {title:'Python SDK',kind:'sdk',provider:'python'},
  node_sdks: {title:'Node.js SDK',kind:'sdk',provider:'nodejs'},
}
const platform = (id?:string) => id==='macos'?'macOS':id==='linux'?'Linux':id==='windows'?'Windows':''
const count = (n:number, noun:string) => n+' '+noun+(n===1?'':'s')
const desktops = new Set(['claude-desktop','claude-duet','chatgpt','codex-app','devin-desktop','grok-bot','chrome','lm-studio','cursor'])
const sourceIds = Object.keys(origins) as SourceId[]
const fallback = (value:boolean|null) => value==null ? 'Unknown' : value ? 'Yes' : 'No'

type Signal = {label:string; tone:string; attention?:boolean}
type Entry = {
  key:string; host:string; id:string; kind:Kind; name:string; origin:string; provider?:string
  mark:string; signal:Signal; observed:number; cached:boolean; note?:string
  item?:Item; tool?:Tool
}
type Node = {
  host:string; entries:Entry[]; connectors:Inventory|null; software:Software|null
  issues:string[]; hidden:number; cached:boolean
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

function toolSignal(tool:Tool):Signal {
  const label=states[tool.state]??pretty(tool.state)
  if(tool.state==='available')return {label,tone:'blue'}
  if(['blocked','failed','unknown'].includes(tool.state))return {label,tone:'warn',attention:true}
  return {label,tone:['current','updated'].includes(tool.state)?'good':'dim'}
}

// Keep evidence attached to the exact source and computer. Installing a
// plugin in two agents is two observations, even if the label is identical.
function inventory(data:ConnectionReport):Node[] {
  const hosts=Object.keys(data.machines).sort((a,b)=>Number(b==='local')-Number(a==='local')||a.localeCompare(b))
  return hosts.map(host=>{
    const {connectors,software:report,scan_failed}=data.machines[host]
    const failed=!!report&&'scan_failed' in report
    const software=failed ? report.previous??null : report
    const entries:Entry[]=[], issues:string[]=[]
    if(scan_failed)issues.push(connectors?'The last check failed. This is an older reading.':'The check failed.')
    if(failed)issues.push(software?'Versions could not be read. These are older.':'Versions could not be read.')
    let hidden=0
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
        name:nameOf(item.id),mark:item.id, signal:signal(item), observed:connectors!.observed_at, cached:scan_failed,
        note:item.tools==null?undefined:count(item.tools,'tool'),
      })
    }
    for(const [id,tool] of Object.entries(software?.tools??{})) {
      const desktop=desktops.has(id)
      entries.push({
        key:host+'/software/'+id,id,host,tool,kind:desktop?'desktop':'cli',origin:desktop?'Desktop app':'Command line',
        name:nameOf(id),mark:id==='lms'?'lmstudio':id,signal:toolSignal(tool),
        observed:tool.observed_at||software!.observed_at,cached:failed,note:tool.current??undefined,
      })
    }
    return {host,entries,connectors,software,issues,hidden,cached:scan_failed||failed}
  })
}

const compact:Partial<Record<Kind,string>>={mcp:'MCP',cli:'CLI',desktop:'Desktop'}
const types=Object.keys(groups) as Kind[]
const statuses={
  all:'Any state', attention:'Needs attention', update:'Update ready', disabled:'Disabled', missing:'Not installed',
}
type Filters = {host:string; kind:Kind|''; status:keyof typeof statuses; query:string}
const initial:Filters={host:'',kind:'',status:'all',query:''}
const perPage=50

function matches(row:Entry,{host,kind,status,query}:Filters) {
  if((host&&host!==row.host)||(kind&&kind!==row.kind))return false
  const catalog=[row.id,row.name,row.host,hostName(row.host),row.origin,row.signal.label,row.provider,row.note,
    groups[row.kind],row.tool?.manager].join(' ').toLowerCase()
  if(!query.toLowerCase().trim().split(/\s+/).every(word=>catalog.includes(word)))return false
  const missing=row.tool?.state==='missing'
  switch(status) {
    case 'missing': return missing
    case 'attention': return !!row.signal.attention
    case 'disabled': return row.item?.enabled===false
    case 'update': return row.tool?.state==='available'
    default: return !missing
  }
}
function tally(node:Node,kind:Kind) {
  if(kind==='cli'||kind==='desktop') {
    if(!node.software||!node.entries.some(row=>row.kind===kind))return null
  } else if(!sourceIds.some(id=>origins[id].kind===kind&&node.connectors?.sources[id]?.state==='ok'))return null
  return node.entries.filter(row=>row.kind===kind&&row.tool?.state!=='missing').length
}

// What a check does on the computers, wherever somebody can ask for one.
const starts='A check can start the MCP servers you have set up.'

function MachineTable({nodes,filters,choose,now}:{
  nodes:Node[]; filters:Filters; choose:(host:string,kind:Kind|'')=>void; now:number
}) {
  const problems=nodes.filter(node=>node.issues.length)
  const hidden=nodes.reduce((sum,n)=>sum+n.hidden,0)
  return <section className="cnMachines" aria-label="Computers">
    <div className="tableWrap cnMatrix"><table aria-label="Tools by computer">
      <thead><tr><th scope="col">Computer</th>
        {types.map(kind=><th key={kind} scope="col">
          <button aria-pressed={filters.kind===kind&&!filters.host} onClick={()=>choose('',kind)} title={'Show '+groups[kind].toLowerCase()+' on all computers'}>
            {compact[kind]??groups[kind]}
          </button>
        </th>)}
      </tr></thead>
      <tbody>{nodes.map(node=>{
        const {host,connectors,cached}=node
        const at=connectors?.observed_at
        const system=platform(node.software?.platform)
        const Icon=host==='local'?Monitor:Network
        return <tr key={host} className={filters.host===host?'cnSelected':''}>
          <th scope="row">
            <button className="cnMachine" onClick={()=>choose(host,'')} aria-pressed={filters.host===host&&!filters.kind}
              aria-label={'Filter by '+hostName(host)} title={hostName(host)}>
              <Icon size={16}/>
              <span><strong>{hostName(host)}</strong>
                <small className={cached?'warn':''} title={at?absolute(at):undefined}>
                  {cached?'Check failed':at?[system,elapsed(at,now)].filter(Boolean).join(', '):'Not checked'}
                </small></span>
            </button>
          </th>
          {types.map(kind=>{
            const value=tally(node,kind)
            const label=groups[kind].toLowerCase()+' on '+hostName(host)
            return <td key={kind}>{value==null
              ? <span title={'No report for '+label} aria-label={'No report for '+label}>—</span>
              : <button onClick={()=>choose(host,kind)} aria-label={value+' '+label}
                  aria-pressed={filters.host===host&&filters.kind===kind}>
                  {value}
                </button>}</td>
          })}
        </tr>
      })}</tbody>
    </table></div>
    <div className="cnCaption">
      <span>{starts}</span>
      {(hidden>0||problems.length>0)&&<details>
        <summary className={problems.length?'warn':''}>
          {problems.length>0&&<CircleAlert size={13}/>}
          {problems.length?'Not everything was read':hidden+' with an unknown name'}
          <ChevronDown size={13}/>
        </summary>
        <div>{nodes.filter(n=>n.issues.length||n.hidden>0).map(node=><div key={node.host}>
          <strong>{hostName(node.host)}</strong>
          {node.hidden>0&&<p>{node.hidden} more that Spool does not know. It keeps only their number.</p>}
          {node.issues.map(text=><p key={text}>{text}</p>)}
        </div>)}</div>
      </details>}
    </div>
  </section>
}

function ProductMark({row,size=21}:{row:Entry;size?:number}) {
  const Icon=symbols[row.kind],mark=brandKey(row.mark)
  return mark?<Brand id={mark} size={size}/>:<Icon size={size} aria-hidden/>
}

function Result({row}:{row:Entry}) {
  return <span className={'status '+row.signal.tone}><Dot tone={row.signal.tone}/>{row.signal.label}</span>
}

function Listings({nodes,data,snapshot,onWorker,onUpdates}:Pick<Props,'snapshot'|'onWorker'|'onUpdates'> & {nodes:Node[]; data:ConnectionReport}) {
  const [filters,setFilters]=useLasting<Filters>('connections.filters',initial)
  const [limit,setLimit]=useLasting('connections.limit',perPage)
  const [selected,setSelected]=useState<string|null>(null)
  // What needs somebody stands first. The rest keeps the order of its computer.
  const rows=useMemo(()=>nodes.flatMap(n=>n.entries).sort((a,b)=>Number(!!b.signal.attention)-Number(!!a.signal.attention)),[nodes])
  const current=selected?rows.find(row=>row.key===selected):null
  // A removed integration must not reopen its dialog when a later report brings it back.
  useEffect(()=>{if(selected&&!current)setSelected(null)},[selected,current])
  const filtered=rows.filter(row=>matches(row,filters)), many=nodes.length>1
  const resettable=!!(filters.host||filters.query||filters.kind||filters.status!=='all')
  function change(update:Partial<Filters>){setFilters(f=>({...f,...update}));setLimit(perPage)}
  function choose(host:string,kind:Kind|''){
    change(filters.host===host&&filters.kind===kind?initial:{...initial,host,kind})
  }
  return <>
    <MachineTable nodes={nodes} filters={filters} choose={choose} now={Math.max(data.as_of,snapshot.as_of)}/>
    <section className="cnCatalog" aria-label="Tools">
      <div className="cnFilters">
        <label className="search"><Search size={15}/>
          <input type="search" placeholder="Filter tools" aria-label="Filter tools"
            value={filters.query} onChange={e=>change({query:e.target.value})}/>
        </label>
        <select aria-label="State" value={filters.status} onChange={e=>change({status:e.target.value as Filters['status']})}>
          {Object.entries(statuses).map(([id,label])=><option key={id} value={id}>{label}</option>)}
        </select>
        <span role="status">{count(filtered.length,'result')}</span>
        {resettable&&<button className="link" onClick={()=>change(initial)}>Clear filters</button>}
      </div>
      {filtered.length>0?<div className={'cnEntries'+(many?'':' cnOne')}>
        <div className="cnGrid cnColumns" aria-hidden>
          <span>Tool</span><span>Source</span>{many&&<span>Computer</span>}<span>State</span>
        </div>
        {filtered.slice(0,limit).map(row=><button key={row.key} className="cnGrid cnEntry"
          onClick={()=>setSelected(row.key)} aria-haspopup="dialog">
          <span className="cnTitle"><ProductMark row={row}/><span>
            <strong title={row.name}>{row.name}</strong>
            {row.note&&<small title={row.note}>{row.note}</small>}
          </span></span>
          <span className="cnOrigin">
            {row.item&&row.provider&&<Brand id={row.provider} size={19}/>}
            <span>{row.origin}</span>
          </span>
          {many&&<span className="cnLocation" title={hostName(row.host)}>{hostName(row.host)}</span>}
          <span className="cnSignal"><Result row={row}/>{row.cached&&<small>Older reading</small>}</span>
          <ChevronRight className="cnChevron" size={15}/>
        </button>)}
        {filtered.length>limit&&<button className="link cnMore" onClick={()=>setLimit(n=>n+perPage)}>
          Show {Math.min(filtered.length-limit,perPage)} more<ChevronDown size={14}/>
        </button>}
      </div>:<Empty icon={Plug} title={resettable?'No tool matches':'No tools here'}
        body={resettable?'Try another word, computer or state.':'Nothing Spool knows is installed on these computers.'}/>}
    </section>
    {current&&<Inspector row={current} rows={rows} snapshot={snapshot} select={setSelected}
      close={()=>setSelected(null)} onWorker={onWorker} onUpdates={onUpdates}/>}
  </>
}

function Evidence({row}:{row:Entry}) {
  const {item,tool,kind}=row
  if(item)return <>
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
  if(tool)return <>
    <Detail label="Installed">{tool.current??(tool.state==='missing'?'No':'Version unknown')}</Detail>
    <Detail label="Available">{tool.available??'Unknown'}</Detail>
    <Detail label="Managed by">{tool.manager==='npm'?'npm':pretty(tool.manager)}</Detail>
    <Detail label="Last check">{pretty(tool.detail)}</Detail>
  </>
  return null
}

type InspectorProps = Pick<Props,'snapshot'|'onWorker'|'onUpdates'> & {
  row:Entry; rows:Entry[]; select:(key:string)=>void; close:()=>void
}
function Inspector({row,rows,snapshot,select,close,onWorker,onUpdates}:InspectorProps) {
  const dialog=useRef<HTMLDialogElement>(null)
  const body=useRef<HTMLDivElement>(null)
  // Closed while still on the page, so focus returns to the row that opened it.
  useLayoutEffect(()=>openDialog(dialog.current!),[])
  useEffect(()=>{body.current?.scrollTo(0,0);dialog.current?.focus()},[row.key])
  const here=Object.keys(snapshot.workers).filter(id=>(snapshot.workers[id].peer??'local')===row.host)
  const related=rows.filter(other=>other.key!==row.key&&other.id===row.id&&other.item&&row.item)
  function leave(action:()=>void){close();action()}
  return <dialog ref={dialog} className="cnSheet" aria-label={row.name+' details'}
    onKeyDown={e=>e.stopPropagation()} onCancel={e=>{e.preventDefault();close()}}
    onClick={e=>{if(e.target===e.currentTarget)close()}}>
    <div className="modalContent">
      <div className="modalTitle"><h2 className="cnSheetTitle"><ProductMark row={row} size={25}/><span>{row.name}</span></h2>
        <IconButton text="Close" icon={X} run={close}/>
      </div>
      <div className="body" ref={body}>
        <div className="between"><Host name={row.host==='local'?null:row.host}/><Result row={row}/></div>
        {row.cached&&<p className="hint">The last check failed. This is an older reading.</p>}
        <div>
          <Detail label="Source">{row.origin}</Detail>
          <Detail label="Read">{absolute(row.observed)}</Detail>
          <Evidence row={row}/>
        </div>
        {here.length>0&&<section className="cnRelated">
          <h3>Agents on this computer</h3>
          <p className="caption">What an agent may use depends on its own settings.</p>
          {here.map(id=><button key={id} onClick={()=>leave(()=>onWorker(id))}>
            <WorkerLabel id={id}/><State id={id} s={snapshot}/><ArrowUpRight size={15}/>
          </button>)}
        </section>}
        {related.length>0&&<section className="cnRelated">
          <h3>{row.name} elsewhere</h3>
          {related.map(other=><button key={other.key} onClick={()=>select(other.key)}>
            <span>{other.origin}<small>{hostName(other.host)}</small></span>
            <Result row={other}/><ChevronRight size={14}/>
          </button>)}
        </section>}
      </div>
      {row.tool&&<div className="modalActions">
        <button className="btn primary" onClick={()=>leave(onUpdates)}><Download size={15}/>Updates</button>
      </div>}
    </div>
  </dialog>
}

export function Connections({app,data,snapshot,busy,onRefresh,onWorker,onUpdates}:Props & {app:App}) {
  const [tab,setTab]=useLasting<'tools'|'access'>('connections.tab','tools')
  const access=useReport<AccessReport>(app,tab==='access'?{op:'accessReport',refresh:false}:null,30000)
  const nodes=useMemo(()=>data?inventory(data):[],[data])
  const check=(name:string,busy:boolean,run:()=>void,title:string)=><button className="btn" onClick={run} disabled={busy} aria-busy={busy} title={title}>
    <RefreshCw size={15} className={busy?'spin':''}/>{busy?'Checking…':name}</button>
  return <div className="view connections">
    <div className="intro">
      <div><h1>Connections</h1><div className="segmented" role="group" aria-label="Views of connections">
        <button aria-pressed={tab==='tools'} onClick={()=>setTab('tools')}>Tools</button>
        <button aria-pressed={tab==='access'} onClick={()=>setTab('access')}>Sign-ins</button>
      </div></div>
      {tab==='tools'?<div className="cnActions">
        <button className="btn" onClick={onUpdates}><Download size={15}/>Updates</button>
        {check('Check tools',busy,onRefresh,starts)}
      </div>:check('Check sign-ins',access.busy,()=>void access.load({op:'accessReport',refresh:true}),
        'Antigravity may contact Google to answer. No model runs, and no sign-in leaves its computer.')}
    </div>
    {tab==='access'?<AccessMatrix app={app} report={access}/>:
      data&&nodes.some(n=>n.connectors||n.software||n.issues.length)?<Listings nodes={nodes} data={data} snapshot={snapshot} onWorker={onWorker} onUpdates={onUpdates}/>:
      <Empty icon={Plug} title={busy?'Checking…':'No tools were read yet'} body={'Check tools lists the apps, plugins and MCP servers your agents can use. '+starts}/>}
  </div>
}
