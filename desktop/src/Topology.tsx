import { Brand,brandKey,identityMark } from './brands'
import { useId, useLayoutEffect, useMemo, useRef, useState } from 'react'
import {
  ArrowLeft, ArrowRight, Bot, Boxes, ChevronLeft, ChevronRight, CircleGauge, Cloud, Cpu,
  GitBranch, Laptop, Maximize2, MessageSquare, Minus, MousePointer2, Network, Plug,
  Plus, RefreshCw, Search, Server, Users, Workflow, X, type LucideIcon,
} from 'lucide-react'
import type { App } from './useSpool'
import type { TopologyEdge, TopologyNode, TopologyReport, Worker } from './types'
import { absolute, agentColor, currentJobs, elapsed, formatNum, nextStatus, percent, pretty, targetLabel, until, workerName, workerState } from './model'
import { Dot, Empty, IconButton, Mark, Spin, WorkerMark } from './ui'
import './topology.css'

type Group = {id:string; title:string; offset:number; workers:[string,Worker][]}
type Route = 'host'|'group'

function groups(workers:Record<string,Worker>,mode:Route){
  const byId=new Map<string,Group>()
  for(const entry of Object.entries(workers)){
    const w=entry[1]
    const id=mode==='host'?(w.peer||''):w.group
    if(!byId.has(id))byId.set(id,{id,title:id||'This computer',offset:0,workers:[]})
    byId.get(id)!.workers.push(entry)
  }
  const rows=[...byId.values()].sort((a,b)=>a.id.localeCompare(b.id))
  let offset=0
  for(const group of rows){
    group.offset=offset
    offset+=group.workers.length*45+15
  }
  return {rows,height:Math.max(187,offset+29)}
}

// Links meet the ports on each card. These limits match the card widths in
// fleet.css, so the drawing never has to wait for a measurement of every node.
const clamp=(low:number,value:number,high:number)=>Math.min(high,Math.max(low,value))
function ports(width:number){
  const host=clamp(143,width*.22,194)/2,worker=clamp(208,width*.38,320)/2
  return {origin:width*.134+41,hostIn:width*.42-host,hostOut:width*.42+host,worker:width*.785-worker}
}
function bend(x:number,y:number,x2:number,y2:number){
  const k=(x+x2)/2
  return 'M'+x+' '+y+' C'+k+' '+y+' '+k+' '+y2+' '+x2+' '+y2
}
export function Topology({app}:{app:App}){
  const s=app.snapshot!
  const [mode,setMode]=useState<Route>('host')
  const [expanded,setExpanded]=useState(false)
  const gradient=useId().replace(/[^a-z\d]/gi,'')
  const chart=useRef<HTMLDivElement>(null)
  const [width,setWidth]=useState(1000)
  const x=ports(width)
  const {rows,height}=groups(s.workers,mode)
  const total=Object.keys(s.workers).length
  useLayoutEffect(()=>{
    const el=chart.current
    if(!el)return
    const measure=()=>setWidth(el.clientWidth||1000)
    measure()
    const watch=new ResizeObserver(measure)
    watch.observe(el);return()=>watch.disconnect()
  },[total===0])
  const y0=height/2
  const firstY=y0-Math.max(0,(total-1)*45+(rows.length-1)*15)/2
  const pos=(g:Group,index:number)=>g.offset+firstY+index*45
  const middle=(g:Group)=>pos(g,(g.workers.length-1)/2)
  const max=expanded?850:435
  const running=currentJobs(s).filter(j=>j.status==='running')
  const busy=(key:string)=>['Working','Busy'].includes(workerState(s,key,s.workers[key]))
  const show=(id:string)=>app.open({type:'agent',id})
  const openQueue=()=>app.navigate('queue')
  return <section className={'chartPanel'+(expanded?' expanded':'')} aria-label="Fleet topology">
    <div className="chartTools">
      <div className="segmented" aria-label="Group workers by">
        <button aria-pressed={mode==='host'} onClick={()=>setMode('host')}><Laptop size={14}/>Launch hosts</button>
        <button aria-pressed={mode==='group'} onClick={()=>setMode('group')}><Boxes size={14}/>Groups</button>
      </div>
      <div className="chartNote"><Dot tone="blue"/>{running.length} running <span className="sep"/> {s.queue.counts.queued??0} queued</div>
      {height>435&&<IconButton icon={expanded?Minus:Plus} text={expanded?'Collapse fleet':'Expand fleet'} run={()=>setExpanded(!expanded)}/>}
      <IconButton icon={Maximize2} text="Open agents" run={()=>app.navigate('agents')}/>
    </div>
    {total===0?<Empty icon={Workflow} title="No workers enabled" body="Connect an installed local model or a subscription to start routing jobs.">
      <button className="btn" onClick={()=>app.open({type:'factory'})}>Create a connected factory</button></Empty>:
    <div className="chartScroll" style={{maxHeight:max}}>
      <div className="chart" ref={chart} style={{height}}>
        <svg className="wires" width="100%" height={height} viewBox={'0 0 '+width+' '+height} preserveAspectRatio="none" aria-hidden>
          {/* A straight link has no height, so a box-relative gradient would not paint. */}
          <defs><linearGradient id={gradient} gradientUnits="userSpaceOnUse" x1={x.origin} x2={x.hostIn}><stop offset="0%" stopColor="var(--link-strong)"/><stop offset="100%" stopColor="var(--link)"/></linearGradient></defs>
          {rows.map(g=>{
            const m=middle(g), groupActive=g.workers.some(([id])=>busy(id))
            return <g key={g.id}>
              <path d={bend(x.origin,y0,x.hostIn,m)} stroke={groupActive?'var(--brand)':'url(#'+gradient+')'} vectorEffect="non-scaling-stroke"/>
              {g.workers.map(([id,w],i)=><path key={id} d={bend(x.hostOut,m,x.worker,pos(g,i))}
                className={busy(id)?'flow':w.blocked?'closed':''} stroke={busy(id)?'var(--brand)':'var(--link)'} vectorEffect="non-scaling-stroke"/>)}
            </g>
          })}
        </svg>
        <button className="origin" onClick={openQueue} style={{top:y0}} aria-label="Inspect queue">
          <div className={'halo '+(s.queue.consumer_active?'pumping':'')}><Mark size={43}/></div>
          <strong>Spool</strong><small>{nextStatus(s)}</small>
        </button>
        {rows.map(g=>{
          const Icon=mode==='group'?CircleGauge:g.id?Server:Laptop
          const group=mode==='group'?s.groups[g.id]:null
          return <div key={g.id}>
            <button className="node hostNode" style={{top:middle(g)}} onClick={()=>{app.navigate('agents');app.setQuery(g.id||'this computer')}}>
              {mode==='group'&&brandKey(g.id)?<Brand id={g.id}/>:<Icon size={18}/>}
              <span><b>{g.title}</b><small>{group?group.active+' / '+group.slots+' slots in use':
                g.workers.length+(g.workers.length===1?' worker':' workers')}</small></span>
            </button>
            {g.workers.map(([id,w],i)=>{
              const state=workerState(s,id,w)
              const target=w.target&&targetLabel(w.target)
              return <button key={id} style={{top:pos(g,i)}} className={'node workerNode '+(busy(id)?'liveNode':'')}
                onClick={()=>show(id)} title={[workerName(id),target,w.blocked].filter(Boolean).join(' · ')}>
                <WorkerMark id={id} size={21}/>
                <span className="workerName"><b>{workerName(id)}</b>{target&&<small>{target}</small>}</span>
                <span className={'microState '+agentColor(state)}><Dot tone={agentColor(state)}/>{state}</span><ChevronRight size={13}/>
              </button>
            })}
          </div>
        })}
      </div>
    </div>}
    <button className="chartFooter" onClick={()=>app.navigate('agents')}><GitBranch size={14}/>
      <b>{Object.keys(s.eligible_actions).length}</b> eligible {Object.keys(s.eligible_actions).length===1?'route':'routes'} <span>of {Object.keys(s.actions).length} configured</span>
      <span className="push"/><span>Inspect routes</span><ChevronRight size={14}/></button>
  </section>
}

const kinds=new Map<string,[string,LucideIcon]>([
  ['worker',['Workers',Bot]],['host',['Hosts',Server]],['account',['Accounts',Boxes]],
  ['model',['Models',Cpu]],['window',['Usage windows',CircleGauge]],['agent',['Agents',Bot]],
  ['team',['Teams',Users]],['session',['Sessions',MessageSquare]],['channel',['Channels',GitBranch]],
  ['computer',['Computer use',MousePointer2]],['cloud',['Cloud services',Cloud]],['tool',['Tools',Plug]],
])
const kindTitle=(kind:string)=>kind==='window'?'Usage window':kind==='computer'?'Computer use':pretty(kind)
const isActive=(node:TopologyNode)=>!!node.active||['active','running'].includes(node.state)
const tint=(state:string)=>{
  if(['available','connected','observed'].includes(state))return 'good'
  if(['active','running'].includes(state))return 'blue'
  if(['blocked','exhausted'].includes(state))return 'bad'
  if(['paused','stale','unverified'].includes(state))return 'warn'
  return 'dim'
}
const pageSize=8
type DisplayNode=TopologyNode&{workerMark?:ReturnType<typeof identityMark>}
type Link={node:DisplayNode; edge:TopologyEdge; incoming:boolean}
type Entry={node:DisplayNode; links:Link[]; terms:string}
type Selection={id:string; query:string; kind:string; state:string; page:number}
const initial:Selection={id:'',query:'',kind:'',state:'',page:0}

// Keep only explicit, directed edges in this pool. A shared provider name
// alone cannot establish that a machine has access to a particular model.
function indexGraph(report:TopologyReport){
  const byId=new Map<string,Entry>()
  const counts=new Map<string,number>(),states=new Set<string>()
  const names=new Map<string,number>()
  for(const node of report.nodes){
    byId.set(node.id,{node:{...node},links:[],terms:''})
    names.set(node.kind+':'+node.label,(names.get(node.kind+':'+node.label)??0)+1)
    counts.set(node.kind,(counts.get(node.kind)??0)+1)
    states.add(node.state)
  }
  // The same CLI or connector may be present on several machines. Label
  // duplicates from explicit installation links, including a client that
  // exposes a connector. Never derive host names from private IDs.
  const hostByNode=new Map<string,string>()
  for(const edge of report.edges){
    const from=byId.get(edge.from),to=byId.get(edge.to)
    if(!from||!to)continue
    if(to.node.kind==='host')hostByNode.set(edge.from,to.node.label)
    if(from.node.kind==='host')hostByNode.set(edge.to,from.node.label)
    from.links.push({node:to.node,edge,incoming:false})
    if(from!==to)to.links.push({node:from.node,edge,incoming:true})
  }
  for(const {node,links} of byId.values()){
    // Only a worker key or a single explicit operator binding can supply
    // this fallback. A display label or delegation edge is insufficient.
    if(node.kind==='agent'||node.kind==='worker'){
      const bindings=links.filter(l=>!l.incoming&&l.edge.relation==='operates'&&l.node.kind==='worker')
      const worker=node.kind==='worker'?node:bindings.length===1?bindings[0].node:undefined
      const id=worker?.id.startsWith('worker:')?worker.id.slice(7):undefined
      node.workerMark=identityMark(node.provider)??identityMark(worker?.provider,id)
    }
    if((names.get(node.kind+':'+node.label)??0)<2)continue
    const parent=links.find(l=>l.incoming&&l.edge.relation==='exposes')?.node
    const host=hostByNode.get(node.id)??(parent&&hostByNode.get(parent.id))
    const source=parent&&node.kind==='tool'?node.evidence[0]:undefined
    if(host)node.label+=' · '+host+(source?' · '+source:'')
  }
  const order=[...kinds.keys()]
  const rank=(node:TopologyNode)=>order.indexOf(node.kind)<0?order.length:order.indexOf(node.kind)
  const compare=(a:TopologyNode,b:TopologyNode)=>Number(isActive(b))-Number(isActive(a))||
    rank(a)-rank(b)||a.label.localeCompare(b.label)||a.id.localeCompare(b.id)
  const rows=[...byId.values()]
  for(const row of rows){
    const {node,links}=row
    links.sort((a,b)=>compare(a.node,b.node)||a.edge.relation.localeCompare(b.edge.relation))
    row.terms=[node.label,node.kind,kindTitle(node.kind),node.state,node.provider,
      ...node.evidence,...links.map(l=>pretty(l.edge.relation))].join(' ').toLowerCase()
  }
  rows.sort((a,b)=>compare(a.node,b.node))
  return {rows,counts,states:[...states].sort()}
}

function TopologyMark({node,size=18}:{node:DisplayNode; size?:number}){
  const Icon=kinds.get(node.kind)?.[1]??Network
  if(node.workerMark!==undefined)return node.workerMark?<Brand id={node.workerMark} size={size}/>:<Icon size={size} aria-hidden/>
  const tool=node.kind==='tool'&&brandKey(node.label)
  const brand=tool?node.label:node.provider||(['model','cloud'].includes(node.kind)?node.label:'')
  return brandKey(brand)?<Brand id={brand} size={size}/>:<Icon size={size} aria-hidden/>
}

function Pager({name,index,total,go}:{name:string; index:number; total:number; go:(page:number)=>void}){
  if(total<=pageSize)return null
  return <span className="tpPager">
    <IconButton icon={ChevronLeft} text={'Previous '+name} run={()=>go(index-1)} disabled={!index}/>
    {index*pageSize+1}–{Math.min((index+1)*pageSize,total)}
    <IconButton icon={ChevronRight} text={'Next '+name} run={()=>go(index+1)} disabled={(index+1)*pageSize>=total}/>
  </span>
}

function balance(node:TopologyNode,now:number){
  if(node.remaining_bps==null||node.remaining_bps<0||node.remaining_bps>10000||
    ['unknown','stale','unverified','documented'].includes(node.state)||
    (node.reset_at!=null&&node.reset_at<=now))return null
  return percent(node.remaining_bps/100)
}

function NodeGraph({focus,edges,now,visit}:{focus:TopologyNode; edges:Link[]; now:number; visit:(id:string)=>void}){
  const [hover,setHover]=useState<number|null>(null)
  const [key,setKey]=useState<number|null>(null)
  const highlight=key??hover
  const mid=Math.ceil(edges.length/2)
  const wires=edges.map((link,i)=>{
    const left=i<mid
    const side=left?mid:edges.length-mid
    const y=180+((left?i:i-mid)-(side-1)/2)*85
    return {...link,left,y,lit:highlight===i}
  })
  const remaining=balance(focus,now)
  return <div className="tpGraph" role="group" aria-label={'Connections for '+focus.label}>
    <svg className="tpWires" width="100%" height="360" preserveAspectRatio="none" viewBox="0 0 1000 360" aria-hidden>
      {wires.map(({node,y,incoming,left,lit},i)=>{
        const x=left?312:688
        return <path key={i} d={incoming?bend(x,y,500,180):bend(500,180,x,y)} vectorEffect="non-scaling-stroke"
          className={lit?'tpLit':node.state==='running'?'tpFlow':node.state==='documented'?'tpPotential':''}/>
      })}
    </svg>
    <div className="tpHub">
      <span className={'tpHalo'+(isActive(focus)?' tpPulsing':'')}><TopologyMark node={focus} size={32}/></span>
      <div><small>{kindTitle(focus.kind)}</small>
        <strong title={focus.label}>{focus.label}</strong>
        <span className={'status '+tint(focus.state)}><Dot tone={tint(focus.state)}/>{pretty(focus.state)}</span>
        {remaining&&<span>{remaining} left</span>}</div>
    </div>
    {wires.map(({node,edge,incoming,left,y,lit},i)=>{
      const Arrow=left===incoming?ArrowRight:ArrowLeft
      const relation=pretty(edge.relation)
      const title=(incoming?node.label:focus.label)+' → '+relation.toLowerCase()+' → '+(incoming?focus.label:node.label)
      const leftOver=balance(node,now)
      return <button key={i} className={'tpLeaf '+(left?'tpLeft':'tpRight')+(lit?' tpLit':'')}
        style={{top:y}} title={title} aria-label={'Focus '+node.label+' · '+title}
        onPointerEnter={()=>setHover(i)} onPointerLeave={()=>setHover(null)}
        onFocus={()=>setKey(i)} onBlur={()=>setKey(null)} onClick={()=>visit(node.id)}>
        <span className="tpName"><TopologyMark node={node} size={20}/><b>{node.label}</b>
          <Dot tone={tint(node.state)}/></span>
        <small>{kindTitle(node.kind)} · {leftOver?leftOver+' left':pretty(node.state)}</small>
        <span className="tpRelation"><Arrow size={13}/><span><i>{incoming?'Incoming':'Outgoing'} · </i>{relation}</span></span>
      </button>
    })}
    {!edges.length&&<small className="tpAlone">No relationships in this report</small>}
  </div>
}

function NodeEvidence({node,now}:{node:TopologyNode; now:number}){
  const remaining=balance(node,now)
  return <section className="tpEvidence" aria-label="Node evidence">
    <div>
      <div className="tpName"><TopologyMark node={node} size={23}/><h3>{node.label}</h3></div>
      <div className="tpFacts">
        <span>{kindTitle(node.kind)}</span>
        <span className={'status '+tint(node.state)}><Dot tone={tint(node.state)}/>{pretty(node.state)}</span>
        {node.active!=null&&<span>{formatNum(node.active)} active</span>}
        {node.observed_at!=null&&<span title={absolute(node.observed_at)}>Observed {elapsed(node.observed_at,now).toLowerCase()}</span>}
      </div>
      {remaining&&<div className="tpBalance">
        <strong>{remaining} remaining</strong>
        <span><i style={{width:node.remaining_bps!/100+'%'}}/></span>
      </div>}
      {node.reset_at!=null&&<small title={absolute(node.reset_at)}>
        {node.kind==='account'?'Expires '+absolute(node.reset_at):
          node.reset_at>now?'Resets in '+until(node.reset_at,now):'Reset due · refresh to check'}</small>}
    </div>
    <div className="tpSource">
      <b>Evidence</b>
      {node.evidence.length?<ul>{node.evidence.map((line,i)=><li key={i}>{line}</li>)}</ul>:
        <p>No supporting observations in this report.</p>}
      {node.state==='documented'&&<p>Documented support alone does not confirm access on this machine.</p>}
      {node.state==='stale'&&<p>Refresh before relying on this reading.</p>}
    </div>
  </section>
}

type GraphProps={report:TopologyReport|null; refresh:()=>void; busy:boolean}
export function AgentTopology({report,refresh,busy}:GraphProps){
  if(!report)return busy?<Spin text="Loading topology…"/>:
    <Empty icon={Network} title="Waiting for topology" body="Load the current factory’s connections to inspect routes.">
      <button className="btn" onClick={refresh}>Refresh topology</button></Empty>
  return <Explorer key={report.pool_sha256} report={report} refresh={refresh} busy={busy}/>
}

function Explorer({report,refresh,busy}:{report:TopologyReport; refresh:()=>void; busy:boolean}){
  const {rows,counts,states}=useMemo(()=>indexGraph(report),[report])
  const [pick,setPick]=useState(initial)
  const [history,setHistory]=useState<Selection[]>([])
  const heading=useRef<HTMLHeadingElement>(null)
  const {kind,query,state}=pick
  const matches=useMemo(()=>{
    const terms=query.toLowerCase().trim().split(/\s+/)
    return rows.filter(({node,terms:text})=>(!kind||node.kind===kind)&&(!state||node.state===state)&&
      terms.every(t=>text.includes(t)))
  },[rows,kind,query,state])
  const selected=Math.max(0,matches.findIndex(row=>row.node.id===pick.id))
  const start=Math.floor(selected/pageSize)*pageSize
  const current=matches[selected]
  const node=current?.node
  const page=current&&pick.id===node.id?Math.min(pick.page,Math.max(0,Math.ceil(current.links.length/pageSize)-1)):0
  const back=history.at(-1)
  const filtered=!!(kind||state||query)
  const filter=(changes:Partial<Selection>)=>setPick({...pick,...changes,page:0,id:''})
  function visit(id:string,focus=false){
    if(node.id===id)return
    setHistory(h=>[...h.slice(-19),{...pick,id:node.id,page}])
    const next=matches.some(row=>row.node.id===id)?pick:initial
    setPick({...next,id,page:0})
    if(focus)heading.current?.focus({preventScroll:true})
  }
  return <section className="tpExplorer" aria-label="Agent topology" aria-busy={busy}>
    <div className="tpFilters">
      <div className="search">
        <Search size={15} aria-hidden/>
        <input value={query} aria-label="Search topology" placeholder="Find a node or relationship"
          onChange={event=>filter({query:event.target.value})}
          onKeyDown={event=>{if(event.key==='Escape')filter({query:''})}}/>
        {query&&<IconButton icon={X} text="Clear topology search" run={()=>filter({query:''})}/>}
      </div>
      <select aria-label="Node type" value={kind} onChange={event=>filter({kind:event.target.value})}>
        <option value="">All types</option>
        {[...new Set([...kinds.keys(),...counts.keys(),kind])].filter(k=>k&&(counts.has(k)||k===kind)).map(k=>
          <option key={k} value={k}>{kinds.get(k)?.[0]??pretty(k)} ({counts.get(k)??0})</option>)}
      </select>
      <select aria-label="Node state" value={state} onChange={event=>filter({state:event.target.value})}>
        <option value="">All states</option>
        {[...new Set([...states,state])].filter(Boolean).map(s=><option value={s} key={s}>{pretty(s)}</option>)}
      </select>
      {filtered&&<button className="link" onClick={()=>setPick(initial)}>Reset filters</button>}
      <span className="push"/>
      <button className="btn" onClick={refresh} disabled={busy}>
        <RefreshCw size={14} className={busy?'spin':''}/>{busy?'Refreshing…':'Refresh topology'}
      </button>
    </div>
    {!current?<Empty icon={Network} title={rows.length?'No matching nodes':'No nodes reported'}
      body={rows.length?'Search a different label, relation or source.':'Connect a worker or service to start mapping the fleet.'}/>:
    <>
      <div className="tpMap">
        <div className="tpDirectory" role="group" aria-label="Topology directory">
          <div className="tpStrip">
            <b>{formatNum(matches.length)} {matches.length===1?'node':'nodes'}</b>
            <Pager name="nodes" total={matches.length} index={start/pageSize}
              go={page=>setPick({...pick,id:matches[page*pageSize].node.id,page:0})}/>
          </div>
          <div className="tpList">
            {matches.slice(start,start+pageSize).map(({node:n})=>
              <button key={n.id} aria-label={kindTitle(n.kind)+' · '+n.label} aria-pressed={n.id===node.id}
                title={n.label+' · '+pretty(n.state)} onClick={()=>visit(n.id)}>
                <TopologyMark node={n}/><span><b>{n.label}</b><small>{kindTitle(n.kind)}</small></span><Dot tone={tint(n.state)}/>
              </button>)}
          </div>
        </div>
        <div className="tpScene">
          <div className="tpStrip">
            <IconButton icon={ArrowLeft} text="Back to previous node" disabled={!back} run={()=>{
              if(back){setHistory(h=>h.slice(0,-1));setPick(back)}
            }}/>
            <h3 ref={heading} tabIndex={-1} aria-live="polite" title={node.label}>{node.label}</h3>
            <span className="push"/>
            <span>{formatNum(current.links.length)} {current.links.length===1?'link':'links'}</span>
            <Pager name="links" index={page} total={current.links.length}
              go={page=>setPick({...pick,id:node.id,page})}/>
          </div>
          <NodeGraph key={JSON.stringify([node.id,page])} focus={node} now={report.as_of}
            edges={current.links.slice(page*pageSize,(page+1)*pageSize)} visit={id=>visit(id,true)}/>
        </div>
      </div>
      <NodeEvidence node={node} now={report.as_of}/>
    </>}
    <div className="tpFoot"><span>{formatNum(rows.length)} nodes · {formatNum(report.edges.length)} relationships</span>
      <span>Snapshot {absolute(report.as_of)}</span></div>
  </section>
}
