import { useEffect, useMemo, useRef, useState } from 'react'
import {
  ArrowUpRight, Boxes, Cable, ChevronDown, ChevronRight, CircleAlert, CodeXml,
  Download, Globe, Layers3, LoaderCircle, Monitor, Network, Plug, Puzzle, RefreshCw, Search,
  Settings2, Terminal, Users, X, type LucideIcon,
} from 'lucide-react'
import { Brand, brandKey, identityMark } from './brands'
import { absolute, agentColor, elapsed, meterName, pretty, workerName, workerState } from './model'
import type { Snapshot } from './types'
import { Detail, Dot, Empty, Host, IconButton, State, WorkerLabel } from './ui'
import type { App } from './useSpool'
import { AccessMatrix } from './AccessMatrix'
import './connections.css'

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
type Route = {
  host:string; enabled:boolean; kind:'cli'|'local_api'|'api'|'worker'|'external'; provider:string|null
  group:string; billing:string; probe:boolean; capabilities:string[]; windows:string[]; model:string|null
}
export type ConnectionReport = {
  version:number; as_of:number; pool_sha256:string
  machines:Record<string,Machine>; routes:Record<string,Route>
}
type Props = {
  data:ConnectionReport|null; snapshot:Snapshot; busy:boolean; onRefresh:()=>void
  onWorker:(id:string)=>void; onUpdates:()=>void; onSettings:()=>void
}

const groups = {
  app: 'Apps', plugin: 'Plugins', mcp: 'MCP servers', sdk: 'SDKs',
  worker: 'Workers', api: 'APIs', cli: 'Command-line tools', desktop: 'Desktop apps',
}
type Kind = keyof typeof groups
const symbols:Record<Kind,LucideIcon> = {
  app:Layers3, plugin:Puzzle, mcp:Cable, sdk:CodeXml, worker:Users, api:Globe, cli:Terminal, desktop:Monitor,
}
const origins:Record<SourceId, {title:string; kind:Kind; provider:string}> = {
  codex_apps: {title:'Codex app',kind:'app',provider:'codex'},
  codex_plugins: {title:'Codex plugin',kind:'plugin',provider:'codex'},
  claude_plugins: {title:'Claude plugin',kind:'plugin',provider:'claude'},
  codex_mcp: {title:'Codex MCP',kind:'mcp',provider:'codex'},
  python_sdks: {title:'Python SDK',kind:'sdk',provider:'python'},
  node_sdks: {title:'Node.js SDK',kind:'sdk',provider:'nodejs'},
}
const names = new Map(Object.entries({
  'codex-apps':'Codex Apps', github:'GitHub', gitlab:'GitLab', gmail:'Gmail', 'google-drive':'Google Drive',
  'google-calendar':'Google Calendar', 'google-contacts':'Google Contacts', 'google-docs':'Google Docs',
  'google-maps':'Google Maps', 'google-sheets':'Google Sheets', 'google-slides':'Google Slides',
  'google-workspace':'Google Workspace', 'microsoft-teams':'Microsoft Teams', posthog:'PostHog',
  'cloudflare-docs':'Cloudflare Docs', 'openai-docs':'OpenAI Docs', 'chrome-devtools':'Chrome DevTools',
  'claude-agent':'Claude Agent', 'openai-agents':'OpenAI Agents', 'vercel-ai':'Vercel AI',
  mcp:'MCP', xai:'xAI', 'gemini':'Gemini', lms:'LM Studio CLI', 'lm-studio':'LM Studio',
  'claude-duet':'Claude Duet', 'claude-desktop':'Claude', chatgpt:'ChatGPT', 'codex-app':'Codex',
  'grok-bot':'Grok Bot', 'devin-desktop':'Devin', 'cursor-cli':'Cursor', 'claude':'Claude',
  'grok':'Grok', 'agy':'Antigravity', 'codex':'Codex', 'ollama':'Ollama', 'devin':'Devin',
  'openai':'OpenAI', 'anthropic':'Anthropic', 'glm':'GLM', 'aws':'AWS', 'huggingface':'Hugging Face',
  'typescript-lsp':'TypeScript LSP', 'coderabbit':'CodeRabbit', 'postgres':'PostgreSQL',
  'phantom-secrets':'Phantom Secrets', 'phantom-review':'Phantom Review', 'linkedin':'LinkedIn',
  'ashlr-ao':'Ashlr AO', 'ashlr-stack':'Ashlr Stack', 'mongodb':'MongoDB', 'vscode':'VS Code',
}))
const nameOf = (id:string) => names.get(id) ?? pretty(id)
const platform = (id?:string) => id==='macos'?'macOS':id==='linux'?'Linux':id==='windows'?'Windows':''
const hostName = (id:string) => id==='local' ? 'This computer' : id
const count = (n:number, noun:string) => n+' '+noun+(n===1?'':'s')
const desktops = new Set(['claude-desktop','claude-duet','chatgpt','codex-app','devin-desktop','grok-bot','chrome','lm-studio','cursor'])
const sourceIds = Object.keys(origins) as SourceId[]
const fallback = (value:boolean|null) => value==null ? 'Unknown' : value ? 'Yes' : 'No'

type Signal = {label:string; tone:string; attention?:boolean}
type Entry = {
  key:string; host:string; id:string; kind:Kind; name:string; origin:string; provider?:string
  mark:string; signal:Signal; observed:number; cached:boolean; note?:string
  item?:Item; route?:Route; tool?:Tool
}
type Node = {
  host:string; entries:Entry[]; connectors:Inventory|null; software:Software|null
  issues:string[]; hidden:number; cached:boolean
}

function signal(item:Item):Signal {
  if(item.enabled===false)return {label:'Disabled',tone:'dim'}
  if(item.auth==='signed_out')return {label:'Signed out',tone:'warn',attention:true}
  if(item.callable===true)return {label:'Callable',tone:'good'}
  if(item.callable===false)return {label:'Not callable',tone:'warn',attention:true}
  if(item.reachable===true)return {label:'Connected',tone:'good'}
  if(item.reachable===false)return {label:'Unreachable',tone:'bad',attention:true}
  if(item.enabled===true)return {label:'Enabled',tone:'blue'}
  if(item.auth==='signed_in')return {label:'Signed in',tone:'blue'}
  return {label:'Detected',tone:'dim'}
}

function toolSignal(tool:Tool):Signal {
  if(tool.state==='available')return {label:'Update available',tone:'blue'}
  if(tool.state==='missing')return {label:'Not installed',tone:'dim'}
  if(['blocked','failed','unknown'].includes(tool.state))return {label:pretty(tool.state),tone:'warn',attention:true}
  return {label:pretty(tool.state),tone:['current','updated'].includes(tool.state)?'good':'dim'}
}

function activeWorker(snapshot:Snapshot, id:string, host:string) {
  if(!Object.hasOwn(snapshot.workers,id))return null
  const worker=snapshot.workers[id]
  return (worker.peer||'local')===host ? worker : null
}

// Keep evidence attached to the exact source and machine. Installing a
// plugin in two agents is two observations, even if the label is identical.
function inventory(data:ConnectionReport,snapshot:Snapshot):Node[] {
  const hosts=Object.keys(data.machines).sort((a,b)=>Number(b==='local')-Number(a==='local')||a.localeCompare(b))
  return hosts.map(host=>{
    const {connectors,software:report,scan_failed}=data.machines[host]
    const failed=!!report&&'scan_failed' in report
    const software=failed ? report.previous??null : report
    const entries:Entry[]=[], issues:string[]=[]
    if(scan_failed)issues.push(connectors?'Refresh failed. Showing previous integration results.':'Integration scan failed.')
    if(failed)issues.push(software?'Software scan failed. Showing the previous versions.':'Software scan failed.')
    let hidden=0
    for(const source of sourceIds) {
      const summary=connectors?.sources[source], {title,kind,provider}=origins[source]
      if(!summary)continue
      if(summary.state!=='ok') {
        const message={failed:'scan failed',missing:'tool not found',offline:'not scanned',unsupported:'unsupported command'}
        issues.push(title+' inventory '+message[summary.state]+'.')
        continue
      }
      hidden+=summary.other
      for(const item of summary.items)entries.push({
        key:[host,source,item.id].join('/'), id:item.id, host, kind, origin:title, provider, item,
        name:nameOf(item.id),mark:item.id, signal:signal(item), observed:connectors!.observed_at, cached:scan_failed,
        note:item.tools==null?undefined:count(item.tools,'tool'),
      })
    }
    for(const [id,route] of Object.entries(data.routes)) {
      if(route.host!==host)continue
      const worker=route.enabled ? activeWorker(snapshot,id,host) : null
      const state=!route.enabled?'Disabled':worker?workerState(snapshot,id,worker):'Configured'
      const api=route.kind==='api'||route.kind==='local_api'
      const type=({api:'API',local_api:'Local API',cli:'CLI worker',worker:'Worker',external:'External worker'})[route.kind]
      const provider=route.provider??undefined
      entries.push({
        key:host+'/route/'+id,id,host,route,kind:api?'api':'worker',provider,
        mark:identityMark(provider,id)??'',name:workerName(id),origin:provider?nameOf(provider)+' '+type:type,
        signal:{label:state,tone:agentColor(state),attention:['Blocked','Offline','Restricted'].includes(state)},
        observed:worker?snapshot.as_of:data.as_of,cached:false,note:worker?.model??route.model??route.group,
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

const matrix:Kind[]=['worker','app','plugin','mcp','sdk','cli','desktop']
const compact:Partial<Record<Kind,string>>={mcp:'MCP',cli:'CLI',desktop:'Desktop'}
const types=Object.keys(groups) as Kind[]
const statuses={
  all:'All statuses', attention:'Needs attention', callable:'Callable', connected:'Connected',
  enabled:'Enabled', disabled:'Disabled', signedOut:'Signed out', update:'Update available',
  previous:'Previous results', missing:'Not installed',
}
type Filters = {host:string; kind:Kind|''; status:keyof typeof statuses; query:string}
const initial:Filters={host:'',kind:'',status:'all',query:''}
const perPage=50

function ofKind(row:Entry,kind:Kind|'') {
  return !kind||kind===row.kind||(kind==='worker'&&!!row.route)
}
function matches(row:Entry,filters:Filters) {
  if((filters.host&&filters.host!==row.host)||!ofKind(row,filters.kind))return false
  const catalog=[row.id,row.name,row.host,hostName(row.host),row.origin,row.signal.label,row.provider,row.note,
    row.route?.group,row.route?.billing,row.route?.capabilities.join(' '),row.route?.windows.join(' '),
    groups[row.kind],row.tool?.manager].join(' ').toLowerCase()
  if(!filters.query.toLowerCase().trim().split(/\s+/).every(word=>catalog.includes(word)))return false
  const missing=row.tool?.state==='missing'
  switch(filters.status) {
    case 'missing': return missing
    case 'previous': return row.cached
    case 'attention': return row.cached||row.signal.attention
    case 'callable': return row.item?.callable===true
    case 'connected': return row.item?.reachable===true
    case 'enabled': return row.item?.enabled===true||row.route?.enabled===true
    case 'disabled': return row.item?.enabled===false||row.route?.enabled===false
    case 'signedOut': return row.item?.auth==='signed_out'
    case 'update': return row.tool?.state==='available'
    default: return !missing
  }
}
function tally(node:Node,kind:Kind) {
  if(kind==='cli'||kind==='desktop') {
    if(!node.software||!node.entries.some(row=>row.kind===kind))return null
  } else if(kind!=='worker'&&!sourceIds.some(id=>origins[id].kind===kind&&node.connectors?.sources[id]?.state==='ok'))return null
  return node.entries.filter(row=>ofKind(row,kind)&&row.tool?.state!=='missing').length
}

function MachineTable({nodes,filters,choose,now}:{
  nodes:Node[]; filters:Filters; choose:(host:string,kind:Kind|'')=>void; now:number
}) {
  const problems=nodes.filter(node=>node.issues.length)
  const hidden=nodes.reduce((sum,n)=>sum+n.hidden,0)
  const unscanned=nodes.filter(node=>!node.connectors&&!node.cached).length
  return <section className="cnMachines" aria-label="Machine inventory">
    <div className="tableWrap cnMatrix"><table aria-label="Integrations by machine">
      <thead><tr><th scope="col">Machine</th>
        {matrix.map(kind=><th key={kind} scope="col">
          <button aria-pressed={filters.kind===kind&&!filters.host} onClick={()=>choose('',kind)} title={'Show '+groups[kind].toLowerCase()+' on all machines'}>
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
                  {cached?'Refresh failed':at?[system,elapsed(at,now)].filter(Boolean).join(', '):'Not scanned'}
                </small></span>
            </button>
          </th>
          {matrix.map(kind=>{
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
      <span>{unscanned?count(unscanned,'machine')+' awaiting discovery. ':'Counts include named entries only. '}
        Refresh can start configured MCP servers.</span>
      {(hidden>0||problems.length>0)&&<details>
        <summary className={problems.length?'warn':''}>
          {problems.length>0&&<CircleAlert size={13}/>}
          {problems.length?'Scan details':hidden+(hidden===1?' private entry':' private entries')}
          <ChevronDown size={13}/>
        </summary>
        <div>{nodes.filter(n=>n.issues.length||n.hidden>0).map(node=><div key={node.host}>
          <strong>{hostName(node.host)}</strong>
          {node.hidden>0&&<p>{node.hidden} unrecognized {node.hidden===1?'name was':'names were'} kept private.</p>}
          {node.issues.map(text=><p key={text}>{text}</p>)}
        </div>)}</div>
      </details>}
    </div>
  </section>
}

function ProductMark({row,size=21}:{row:Entry;size?:number}) {
  const Icon=symbols[row.kind]
  const mark=row.route?row.mark:brandKey(row.mark)
  return mark?<Brand id={mark} size={size}/>:<Icon size={size} aria-hidden/>
}

function Result({row}:{row:Entry}) {
  return <span className={'status '+row.signal.tone}><Dot tone={row.signal.tone}/>{row.signal.label}</span>
}

function Listings({data,snapshot,onWorker,onSettings,onUpdates}:Props & {data:ConnectionReport}) {
  const [filters,setFilters]=useState<Filters>(initial)
  const [limit,setLimit]=useState(perPage)
  const [selected,setSelected]=useState<string|null>(null)
  const nodes=useMemo(()=>inventory(data,snapshot),[data,snapshot])
  const rows=useMemo(()=>nodes.flatMap(n=>n.entries),[nodes])
  const current=selected?rows.find(row=>row.key===selected):null
  // A removed integration must not reopen its dialog when a later report brings it back.
  useEffect(()=>{if(selected&&!current)setSelected(null)},[selected,current])
  const filtered=rows.filter(row=>matches(row,filters))
  const resettable=!!(filters.host||filters.query||filters.kind||filters.status!=='all')
  function change(update:Partial<Filters>){setFilters(f=>({...f,...update}));setLimit(perPage)}
  function choose(host:string,kind:Kind|''){
    change(filters.host===host&&filters.kind===kind?initial:{...initial,host,kind})
  }
  return <>
    <MachineTable nodes={nodes} filters={filters} choose={choose} now={Math.max(data.as_of,snapshot.as_of)}/>
    <section className="cnCatalog" aria-label="Integrations inventory">
      <div className="cnFilters">
        <label className="search"><Search size={15}/>
          <input type="search" placeholder="Filter integrations" aria-label="Filter integrations"
            value={filters.query} onChange={e=>change({query:e.target.value})}/>
        </label>
        <select aria-label="Machine" value={filters.host} onChange={e=>change({host:e.target.value})}>
          <option value="">All machines</option>
          {nodes.map(({host})=><option key={host} value={host}>{hostName(host)}</option>)}
        </select>
        <select aria-label="Integration type" value={filters.kind} onChange={e=>change({kind:e.target.value as Filters['kind']})}>
          <option value="">All types</option>
          {types.map(kind=><option key={kind} value={kind}>{groups[kind]}</option>)}
        </select>
        <select aria-label="Status" value={filters.status} onChange={e=>change({status:e.target.value as Filters['status']})}>
          {Object.entries(statuses).map(([id,label])=><option key={id} value={id}>{label}</option>)}
        </select>
      </div>
      <div className="cnResults">
        <span role="status">{count(filtered.length,'result')}</span>
        {resettable&&<button className="link" onClick={()=>change(initial)}>Clear filters</button>}
      </div>
      {filtered.length>0?<div className="cnEntries">
        <div className="cnGrid cnColumns" aria-hidden>
          <span>Integration</span><span>Source</span><span>Machine</span><span>Status</span>
        </div>
        {filtered.slice(0,limit).map(row=><button key={row.key} className="cnGrid cnEntry"
          onClick={()=>setSelected(row.key)} aria-haspopup="dialog">
          <span className="cnTitle"><ProductMark row={row}/><span>
            <strong title={row.name}>{row.name}</strong>
            {row.note&&<small title={row.note}>{row.note}</small>}
          </span></span>
          <span className="cnOrigin">
            {row.item&&row.provider&&<Brand id={row.provider} size={15}/>}
            <span>{row.origin}</span>
          </span>
          <span className="cnLocation" title={hostName(row.host)}>{hostName(row.host)}</span>
          <span className="cnSignal"><Result row={row}/>{row.cached&&<small>Previous result</small>}</span>
          <ChevronRight className="cnChevron" size={15}/>
        </button>)}
        {filtered.length>limit&&<button className="link cnMore" onClick={()=>setLimit(n=>n+perPage)}>
          Show {Math.min(filtered.length-limit,perPage)} more<ChevronDown size={14}/>
        </button>}
      </div>:<Empty icon={Plug} title={resettable?'No matching integrations':'No inventory yet'}
        body={resettable?'Try another machine, type or status.':'Refresh inventory to discover installed tools and apps on these machines.'}/>}
    </section>
    {current&&<Inspector row={current} rows={rows} snapshot={snapshot} select={setSelected}
      close={()=>setSelected(null)} onWorker={onWorker} onUpdates={onUpdates} onSettings={onSettings}/>}
  </>
}

function Evidence({row}:{row:Entry}) {
  const {item,route,tool,kind}=row
  if(item)return <>
    {kind!=='sdk'&&<Detail label="Enabled">{fallback(item.enabled)}</Detail>}
    {kind==='app'&&<Detail label="Callable">{fallback(item.callable)}</Detail>}
    {kind==='mcp'&&<>
      <Detail label="Reachable">{fallback(item.reachable)}</Detail>
      <Detail label="Tools">{item.tools??'Unknown'}</Detail>
    </>}
    <Detail label="Authentication">{item.auth==='unknown'?'Unknown':pretty(item.auth)}</Detail>
    <p className="cnExplanation">{kind==='app'
      ?'Callable means Codex reported at least one permitted tool. Each worker has its own permissions.'
      :kind==='mcp'?'Tool counts may come from a cached catalog. Authentication and connectivity are reported separately.'
      :kind==='plugin'?'Installation and activation are separate. This inventory does not run plugin commands.'
      :'A package marker was found in a standard installation directory. The SDK was not imported.'}</p>
  </>
  if(tool)return <>
    <Detail label="Installed">{tool.current??(tool.state==='missing'?'No':'Version unknown')}</Detail>
    <Detail label="Available">{tool.available??'Unknown'}</Detail>
    <Detail label="Managed by">{tool.manager==='npm'?'npm':pretty(tool.manager)}</Detail>
    <Detail label="Last check">{pretty(tool.detail)}</Detail>
  </>
  if(route)return <>
    <Detail label="Enabled">{fallback(route.enabled)}</Detail>
    <Detail label="Account group">{route.group}</Detail>
    <Detail label="Billing">{route.billing==='api'?'API':pretty(route.billing)}</Detail>
    <Detail label="Health probe">{route.probe?'Configured':'None'}</Detail>
    <Detail label="Model">{route.model??'No tracked model'}</Detail>
    <Detail label="Capabilities">{route.capabilities.join(', ')||'None listed'}</Detail>
    <Detail label="Usage limits">{route.windows.map(meterName).join(', ')||'None listed'}</Detail>
  </>
  return null
}

type InspectorProps = Pick<Props,'snapshot'|'onWorker'|'onUpdates'|'onSettings'> & {
  row:Entry; rows:Entry[]; select:(key:string)=>void; close:()=>void
}
function Inspector({row,rows,snapshot,select,close,onWorker,onUpdates,onSettings}:InspectorProps) {
  const dialog=useRef<HTMLDialogElement>(null)
  const body=useRef<HTMLDivElement>(null)
  useEffect(()=>{
    const d=dialog.current!
    d.showModal()
    return ()=>d.close()
  },[])
  useEffect(()=>{body.current?.scrollTo(0,0);dialog.current?.querySelector('button')?.focus()},[row.key])
  const linked=rows.filter(other=>other.route?.enabled&&row.host===other.host&&activeWorker(snapshot,other.id,other.host))
  const related=rows.filter(other=>other.key!==row.key&&other.id===row.id&&other.item&&row.item)
  const here=row.route?linked.filter(r=>r.id===row.id):linked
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
        {row.cached&&<p className="hint">The latest refresh failed. These details come from the previous report.</p>}
        <div>
          <Detail label="Source">{row.origin}</Detail>
          <Detail label="Observed">{absolute(row.observed)}</Detail>
          <Evidence row={row}/>
        </div>
        {here.length>0&&<section className="cnRelated">
          <h3>{row.route?'Worker':'Workers on this machine'}</h3>
          {!row.route&&<p className="caption">Access depends on the worker’s configuration.</p>}
          {here.map(worker=><button key={worker.key} onClick={()=>leave(()=>onWorker(worker.id))}>
            <WorkerLabel id={worker.id}/><State id={worker.id} s={snapshot}/><ArrowUpRight size={15}/>
          </button>)}
        </section>}
        {related.length>0&&<section className="cnRelated">
          <h3>Other reports for {row.name}</h3>
          {related.map(other=><button key={other.key} onClick={()=>select(other.key)}>
            <span>{other.origin}<small>{hostName(other.host)}</small></span>
            <Result row={other}/><ChevronRight size={14}/>
          </button>)}
        </section>}
      </div>
      <div className="modalActions">
        <button className="btn" onClick={()=>leave(onSettings)}><Settings2 size={15}/>Settings</button>
        {row.tool&&<button className="btn primary" onClick={()=>leave(onUpdates)}><Download size={15}/>Updates</button>}
      </div>
    </div>
  </dialog>
}

export function Connections(props:Props & {app:App}) {
  const [tab,setTab]=useState<'inventory'|'access'>('inventory')
  const {data,snapshot,busy,onRefresh,onSettings,onUpdates}=props
  const report=data?.pool_sha256===snapshot.pool_sha256?data:null
  const total=report?Object.keys(report.machines).length:0
  return <div className="view connections">
    <div className="intro">
      <div><h1>Connections</h1>
        <p>{report?count(total,'machine')+' with '+count(Object.keys(report.routes).length,'configured worker'):'Inspect the tools and workers in this factory.'}</p>
      </div>
      <div className="cnActions">
        <IconButton text="Settings" icon={Settings2} run={onSettings}/>
        <button className="btn" onClick={onUpdates}><Download size={15}/>Updates</button>
        {tab==='inventory'&&<button className="btn primary" onClick={onRefresh} disabled={busy} aria-busy={busy}
          aria-label="Refresh inventory" title="A refresh may start configured MCP servers and connect to providers.">
          {busy?<LoaderCircle className="spin" size={15}/>:<RefreshCw size={15}/>}
          {busy?'Refreshing…':'Refresh inventory'}
        </button>}
      </div>
    </div>
    <div className="filterRow"><div className="segmented">
      <button aria-pressed={tab==='inventory'} onClick={()=>setTab('inventory')}>Inventory</button>
      <button aria-pressed={tab==='access'} onClick={()=>setTab('access')}>Sign-ins</button>
    </div></div>
    {tab==='access'?<AccessMatrix app={props.app}/>:report&&total?<Listings key={report.pool_sha256} {...props} data={report}/>
      :<Empty icon={Boxes} title={busy?'Reading inventory…':data&&!report?'The pool has changed':'Discover installed tools'}
        body={busy?'Waiting for the selected machines.':'Refresh inventory to check this pool. This may start configured MCP servers.'}/>}
  </div>
}
