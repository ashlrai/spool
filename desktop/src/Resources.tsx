import { useCallback, useMemo, useState, type KeyboardEvent } from 'react'
import { Bot, EyeOff, GripVertical, Laptop, LayoutGrid, List, Plug, RefreshCw, Server, Star, Waypoints, Workflow, ChevronRight } from 'lucide-react'
import { useLasting } from './lasting'
import { Brand, brandKey } from './brands'
import { Bus } from './Bus'
import { move, owners, standard, type LayoutState, type Owner } from './layout'
import { absolute, formatNum, jobName, jobsOf, pretty, soloWriters, tones, until, views, workerName, workerState, worksWith, type Mode } from './model'
import { counts, inventory, kinds, matches, moment, tally, timesLeft, type Kind, type Row } from './inventory'
import { Keys, useVault } from './Keys'
import { hostName } from './names'
import { SpoolGauge } from './Spools'
import { Team } from './Team'
import { FleetMap, mapAccount } from './Topology'
import type { InboxThread, Page, TopologyReport } from './types'
import { Dot, Empty, IconButton, ModelLine, SearchBox, State, Switch, useWidth, WorkerLabel, WorkerMark, WorkerNames } from './ui'
import { useReport } from './useReport'
import type { App } from './useSpool'
import { wordsOf } from './vault'
import './resources.css'

const ways:[Page,string][]=[['routes','Who reads and who writes for each kind of job.'],['memory','Decisions and messages the agents share.'],['network','Deliveries, handoffs and devices as they happen.']]
// The first of a long list. The rest is one press away.
const few=24

export function RowMark({row,size=20}:{row:Pick<Row,'kind'|'mark'|'host'|'key'|'worker'|'account'>;size?:number}){
  // Without an account a row is called by its model.
  if(row.worker&&!row.account)return <WorkerMark id={row.worker} of="model" size={size}/>
  if(row.kind!=='computer'&&row.mark)return <Brand id={row.mark} size={size}/>
  const Icon=row.kind==='agent'?Bot:row.key==='host:local'?Laptop:Server
  return <Icon className="rsIcon" size={size}/>
}

/** A pause can outlast a reset. Its deadline need not be the one beside the balance. */
function stateNote(r:Row,now:number,paused:boolean,pausedUntil:number|null|undefined){
  if(r.mode!=='limited')return r.why
  if(r.until&&r.until<=now)return 'Check status'
  if(paused)return r.until?(r.until===pausedUntil?'Paused until ':'Until ')+moment(r.until):r.why
  if(r.until&&r.until!==r.left?.at)return 'Until '+moment(r.until)
  return r.left?.share===0?undefined:r.why
}

function Account({row:r,app,report,grid,leads}:{row:Row;app:App;report:TopologyReport|null;grid:boolean;leads:boolean}){
  const s=app.snapshot!,{worker:id,left,mode}=r,w=id&&!r.disabled?s.workers[id]:undefined,first=!!id&&app.leaders[0]===id
  const jobs=mode==='working'&&w?jobsOf(s,id!):[]
  const open=()=>id?app.open({type:'agent',id,report}):r.node&&report?app.open({type:'node',id:r.node.id,report}):app.setQuery('"'+r.name+'"')
  const low=left?.share!=null&&left.share<=10,now=Math.max(app.now,s.as_of)
  const state=w?.off&&mode==='off'?'Switched off':r.state
  const note=w?.off?'No new jobs':stateNote(r,now,!!w?.blocked?.startsWith('group '),w?s.groups[w.group]?.paused_until:undefined)
  const when=left&&(left.old??(left.unbegun?'Has not started':left.at?(left.at<=now?(left.ends?'Ended':'Reset due'):(left.ends?'Ends in ':'Resets in ')+until(left.at,now)):left.title))
  const balance=(text:string)=>left?.old?'Was '+text:text+' left'
  const tip=left&&[left.title,left.exact&&balance(left.exact),left.age,left.at&&absolute(left.at)].filter(Boolean).join('\n')
  // Nothing said means this computer.
  const elsewhere=r.host&&r.host!==hostName()
  return <li className={'rsRow rs-'+mode} data-thread={r.mark} onClick={e=>{if(!(e.target as Element).closest('button'))open()}}>
    <span className="rsWho"><RowMark row={r}/><span><button className="rsName" title={r.name} onClick={open}>{r.account??r.name}</button>{r.account&&r.worker&&worksWith(r.worker,r.account)!==r.account?<ModelLine id={r.worker}/>:
      r.kind!=='local'&&r.kind!=='computer'&&<small>{kinds[r.kind]}</small>}</span></span>
    <span className="rsWhat">{r.account?r.tool!==r.account&&<span title={r.tool}><span title={r.tool}>{r.tool}</span></span>:r.detail&&r.detail!==r.name&&<span title={r.detail}>{r.model&&brandKey(r.model)&&<Brand id={r.model} size={14}/>}<span title={r.detail}>{r.detail}</span></span>}
      {elsewhere&&<span>On {r.host}</span>}</span>
    <span className="rsLeft">{!left?id&&<span className="secondary">No limit set</span>:
      left.share!=null?<button title={tip} onClick={()=>app.navigate('usage')}>
        {grid?<SpoolGauge left={left.share} old={!!left.old}/>:<i className={'rsBar'+(left.old?' old':low?' low':'')}><i style={{width:left.share+'%'}}/></i>}
        <span className={left.old?'secondary':low?'warn':undefined}>{balance(left.text)}</span><small>{when}</small></button>:
      left.old?<><small>{left.text}</small><button className="link" disabled={app.refreshing} onClick={()=>void app.pull(true)}>Check usage</button></>:<><span>{left.text}</span><small title={left.title}>{when}</small></>}</span>
    <span className="rsState"><span className={'status '+tones[mode]}><Dot tone={tones[mode]}/>{state}</span>
      {jobs.length?<small title={jobs.map(j=>j.id).join(', ')}>{note&&note+' · '}{jobs.length>1?jobs.length+' jobs':jobName(jobs[0].id)}</small>:note&&<small title={note}>{note}</small>}</span>
    {id&&<span className="rsActs">
      {leads&&<button className="iconButton" aria-pressed={first} aria-label={'Ask '+r.name+' first'} title={first?'Asked first when you message the leader':'Ask this one first when you message the leader'}
        onClick={()=>first?app.open({type:'route'}):app.leadFirst(id)}><Star size={15}/></button>}
      <Switch name={r.name} on={!!w&&!w.off} disabled={!w} title={!w?'Turned off in the pool file':w.off?'Turn on':'Turn off'} run={on=>void app.turn(id,on)}/></span>}
  </li>
}

export function Resources({app,state}:{app:App;state:LayoutState}){
  const s=app.snapshot!,{query,setQuery,navigate}=app,{resources:look}=state.layout
  const {data:report,error,busy,load}=useReport<TopologyReport>(app,{op:'topology',refresh:false},15000)
  const [kind,setKind]=useLasting<Kind|''>('agents.kind',''),[mode,setMode]=useLasting<Mode|''>('agents.mode',''),[full,setFull]=useLasting<Owner[]>('agents.full',[])
  const [drag,setDrag]=useState<{from:Owner;over:Owner}|null>(null),[looking,setLooking]=useState(false)
  // A starter pool lists every tool Spool knows, most of them turned off.
  // Those stay out of the way until asked for.
  const [parked,setParked]=useLasting('agents.parked',false),[box,width]=useWidth<HTMLDivElement>(900,20)
  // A saved snapshot can outlive a reading even while the engine is unreachable.
  const all=useMemo(()=>inventory(s,report,Math.max(s.as_of,app.now)),[s,report,app.now]),rows=useMemo(()=>parked?all:all.filter(r=>!r.disabled),[all,parked])
  // A computer takes the state of its agents. Counted beside them it would say it twice.
  const counted=useCallback((r:Row)=>kind?r.kind===kind:r.kind!=='computer',[kind])
  const fits=useCallback((r:Row)=>(!kind||r.kind===kind)&&(!mode||r.mode===mode&&counted(r))&&matches(r,query),[kind,mode,counted,query])
  const found=useMemo(()=>rows.filter(fits),[rows,fits]),more=parked?0:all.filter(r=>r.disabled&&fits(r)).length
  const filtered=!!(kind||mode||query.trim()),{vault,failure,again}=useVault(app)
  const kept=useMemo(()=>vault&&!kind&&!mode?[...vault.keys,...vault.accounts].filter(item=>matches({words:wordsOf(item)},query)):[],[vault,kind,mode,query])
  // A search also finds what is no account: models, allowances, teams.
  const also=useMemo(()=>{
    const text=query.trim().toLowerCase(),own=new Set(rows.map(r=>r.key))
    return !report||kind||mode||text.length<2||text.startsWith('"')?[]:
      report.nodes.filter(n=>!own.has(n.id)&&[n.label,n.kind,n.provider].join(' ').toLowerCase().includes(text)).slice(0,few)
  },[report,rows,kind,mode,query])
  const shown=useMemo(()=>filtered?new Set(found.flatMap(r=>r.worker??[])):undefined,[found,filtered])
  const queue=useCallback(()=>navigate('queue'),[navigate])
  const save=(patch:Partial<typeof look>)=>state.change({resources:{...look,...patch}})
  // Until someone arranges them, the providers that agents run on come first.
  const used=(id:Owner)=>Number(rows.some(r=>r.owner===id&&r.worker&&!r.disabled))
  const order=look.order.join()===standard.resources.order.join()?[...look.order].sort((a,b)=>used(b)-used(a)):look.order
  const agents=rows.filter(r=>r.worker&&!r.disabled),able=agents.length?agents.filter(r=>r.mode==='working'||r.mode==='ready').length:undefined,watched=Object.keys(s.windows).length>0
  // A computer without an agent says nothing about a factory without agents.
  const groups=order.map(id=>({id,rows:found.filter(r=>r.owner===id)})).filter(g=>g.rows.length&&(agents.length||g.id!=='computers'))
  const visible=groups.filter(g=>!look.hidden.includes(g.id)),hidden=groups.filter(g=>look.hidden.includes(g.id))
  const place=(id:Owner,to?:Owner)=>{if(to)save({order:move(order,order.indexOf(id),order.indexOf(to))})}
  const leads=new Set(soloWriters(s)),clear=()=>{setKind('');setMode('');setQuery('')}
  // A handful needs no filters.
  const tools=rows.length>5||filtered||look.map||look.grid
  const checking=busy||looking||app.refreshing
  // Apps, SDKs and agents are only known once somebody has looked for them.
  const unseen=!!report&&!report.nodes.some(n=>n.surface&&n.surface!=='api')
  async function check(){
    if(!app.requireTrust())return
    void app.pull(true);setLooking(true);again()
    // The inventory finds them. The report that follows says how they are tied.
    try{await app.call({op:'integrations',refresh:true})}catch(e){app.report(e)}
    setLooking(false);void load({op:'topology',refresh:true})
  }
  function arrows(e:KeyboardEvent){
    const step=e.key==='ArrowDown'?1:e.key==='ArrowUp'?-1:0,at=e.target as HTMLElement
    if(!step||!at.classList.contains('rsName'))return
    e.preventDefault()
    const all=[...e.currentTarget.querySelectorAll<HTMLElement>('.rsName')]
    all[all.indexOf(at)+step]?.focus()
  }
  return <div className={'view resources'+(width<800?' rsSlim':'')+(width<600?' rsThin':'')} ref={box}>
    <div className="intro"><div><h1>Everything</h1>{able!==undefined&&<p className="lead">{able?able===1?'1 agent can work':formatNum(able)+' agents can work':'No agent can work now'}</p>}
      <div className="rsStates" role="group" aria-label="State">{counts(rows.filter(counted),mode).map(c=>
        <button key={c.mode} aria-pressed={mode===c.mode} onClick={()=>setMode(mode===c.mode?'':c.mode)}><Dot tone={tones[c.mode]}/>{c.text}</button>)}</div></div>
      <button className="btn" disabled={checking} title="Read usage, sign-ins and what is installed on each computer. This may start MCP servers you have set up."
        onClick={()=>void check()}><RefreshCw size={14} className={checking?'spin':''}/>{checking?'Checking…':'Check now'}</button></div>
    {!app.session?.access.trusted&&<button className="noticeRow" onClick={()=>app.open({type:'access'})}>Review this pool to see the tools, keys and agents on its computers.<ChevronRight size={16}/></button>}
    {error&&<p role="alert" className="errorBox">{error}</p>}
    {tools&&<div className="filterRow">
      <div className="segmented" role="group" aria-label="Kind">{(['',...Object.keys(kinds)] as (Kind|'')[]).map(id=>{
        const n=id?rows.filter(r=>r.kind===id).length:rows.length
        return (n>0||kind===id)&&<button key={id} aria-pressed={kind===id} onClick={()=>setKind(id)}>{id?kinds[id]:'All'}<span>{n}</span></button>})}</div>
      <span className="push"/><SearchBox app={app} what="accounts"/>
      <IconButton icon={Waypoints} text={look.map?'Hide the fleet map':'Show the fleet map'} active={look.map} run={()=>save({map:!look.map})}/>
      <IconButton icon={look.grid?List:LayoutGrid} text={look.grid?'Show as a list':'Show as a grid'} run={()=>save({grid:!look.grid})}/>
    </div>}
    {!agents.length&&<Empty icon={Plug} title={watched?'No agent may work yet':'No account is connected yet'} body={watched?
      'Spool only shows what is left of your plans. For agents that work, create a factory and choose “Let these agents work”.':
      'Sign in to a tool such as Claude Code or Codex, or start a local model. Then create a factory that uses it.'}>
      <button className="btn primary" onClick={()=>app.open({type:'factory'})}>{watched?'Create a factory':'Connect an account'}</button></Empty>}
    {look.map&&(agents.length>0||s.accounts?.some(mapAccount))&&<FleetMap app={app} s={s} outside={app.outside} query={query} shown={shown} onPick={setQuery} onQueue={queue}/>}
    {filtered&&<p className="caption" role="status">{found.length} of {rows.length} shown. <button className="link" onClick={clear}>Clear filters</button></p>}
    {visible.length>0&&<div className={look.grid?'rsGrid':'rsList'} onKeyDown={arrows}>{visible.map(({id,rows:list},i)=>{
      const whole=full.includes(id)||list.length<=few,over=drag?.over===id&&drag.from!==id
      return <section key={id} aria-label={owners[id]} className="rsGroup" data-drop={over?order.indexOf(drag.from)<order.indexOf(id)?'after':'before':undefined}
        onDragOver={e=>{if(drag){e.preventDefault();if(drag.over!==id)setDrag({...drag,over:id})}}} onDrop={e=>{e.preventDefault();if(drag)place(drag.from,id);setDrag(null)}}>
        <header draggable onDragStart={e=>{e.dataTransfer.effectAllowed='move';e.dataTransfer.setData('text/plain',owners[id]);setDrag({from:id,over:id})}} onDragEnd={()=>setDrag(null)}>
          <button className="iconButton rsGrip" aria-label={'Move '+owners[id]+', '+(i+1)+' of '+visible.length} title="Drag, or press the up and down arrow keys" onKeyDown={e=>{
            const step=e.key==='ArrowDown'?1:e.key==='ArrowUp'?-1:0,grip=e.currentTarget
            if(step){e.preventDefault();place(id,visible[i+step]?.id);requestAnimationFrame(()=>grip.focus())}}}><GripVertical size={14}/></button>
          <h2>{owners[id]}</h2>{list.length>3&&<span className="secondary">{tally(list)}</span>}
          <span className="push"/><IconButton icon={EyeOff} text={'Hide '+owners[id]} run={()=>save({hidden:[...look.hidden,id]})}/></header>
        <ul>{(whole?list:list.slice(0,few)).map(r=><Account key={r.key} row={r} app={app} report={report} grid={look.grid} leads={!!r.worker&&leads.has(r.worker)}/>)}</ul>
        {!whole&&<button className="link" onClick={()=>setFull([...full,id])}>Show {list.length-few} more</button>}
      </section>})}</div>}
    {!found.length&&!also.length&&!kept.length&&<Empty icon={Workflow} title="Nothing matches" body="Remove a filter to see more."><button className="btn" onClick={clear}>Clear filters</button></Empty>}
    {unseen&&<p className="caption">Check now also finds the other tools, SDKs and agents on your computers. It can start the MCP servers you have set up.</p>}
    {(more>0||parked)&&<p className="caption">{parked?'Accounts that are turned off in the pool file are shown.':more+(more===1?' more is':' more are')+' turned off in the pool file.'} <button className="link"
      onClick={()=>setParked(!parked)}>{parked?'Hide them':more===1?'Show it':'Show them'}</button></p>}
    {hidden.length>0&&<p className="caption rsHidden">Hidden {hidden.map(({id,rows:list})=>
      <button key={id} className="btn" aria-label={'Show '+owners[id]} onClick={()=>save({hidden:look.hidden.filter(x=>x!==id)})}>{owners[id]}<small>{list.length}</small></button>)}</p>}
    {also.length>0&&<section className="rsWays"><h2>Also in this factory</h2><div className="ties">{also.map(n=>
      <button key={n.id} onClick={()=>app.open({type:'node',id:n.id,report:report!})}><span>{pretty(n.kind)}</span><b>{n.label}</b></button>)}</div></section>}
    {failure&&<p role="alert" className="errorBox">{failure}</p>}
    {vault&&(kept.length>0||!filtered&&agents.length>0)&&<Keys app={app} vault={vault} items={kept} grid={look.grid} arrows={arrows}/>}
    {agents.length>0&&<section className="rsWays"><h2>How they work together</h2><dl>
      <div><dt><button className="link" onClick={()=>app.open({type:'route'})}>Leader order</button></dt><dd>Who answers first when you message the leader.</dd></div>
      {ways.map(([id,text])=><div key={id}><dt><button className="link" onClick={()=>navigate(id)}>{views[id]}</button></dt><dd>{text}</dd></div>)}</dl></section>}
  </div>
}

export function Routes({app}:{app:App}){
  const s=app.snapshot!,all=Object.entries(s.actions).filter(([,r])=>[r.writer,...r.readers].every(id=>s.workers[id]))
  // A route with one agent only repeats its name. Those with readers say more, so they stand first.
  const list=all.filter(([id,r])=>[id,...[r.writer,...r.readers].flatMap(w=>[w,workerName(w)])].join(' ').toLowerCase().includes(app.query.trim().toLowerCase()))
    .sort(([,a],[,b])=>Number(!a.readers.length)-Number(!b.readers.length))
  const held=(r:{readers:string[];writer:string})=>[...r.readers,r.writer].find(id=>workerState(s,id,s.workers[id])!=='Ready')
  return <div className="view">
    <div className="intro"><div><h1>Routes</h1><p>{all.filter(([id])=>s.eligible_actions[id]).length} of {all.length} can start now. Spool checks a mission’s files, skills and budget before it picks one.</p></div>
      <SearchBox app={app} what="routes"/></div>
    {list.length?<div className="tableWrap routes"><table><thead><tr><th>Route</th><th>Read first</th><th>Writes</th><th>Can start</th></tr></thead>
      <tbody>{list.map(([id,r])=>{const wait=held(r);return <tr key={id}><td title={id}><b>{id}</b></td><td>{r.readers.length?<WorkerNames ids={r.readers}/>:<span className="dim">Nobody</span>}</td>
        <td><button className="rowButton" onClick={()=>app.open({type:'agent',id:r.writer})}><WorkerLabel id={r.writer}/></button></td>
        <td>{s.eligible_actions[id]?timesLeft(s.eligible_actions[id].funded,' times'):wait?<>{r.readers.length>0&&workerName(wait)+': '}<State s={s} id={wait}/></>:'Not enough left'}</td></tr>})}</tbody></table></div>:
      <Empty icon={Workflow} title="Nothing matches" body="Try the name of a route or an agent."/>}
  </div>
}

/** Shared memory and the network. A thread can be opened from one in the other. */
export function Together({app}:{app:App}){
  const {page,navigate}=app
  const [kept,setKept]=useLasting<{to:Page;thread:InboxThread}|undefined>('together',undefined)
  const thread=kept?.to===page&&kept.thread.session===app.session!.token&&kept.thread.pool===app.snapshot!.pool_sha256?kept.thread:undefined
  const go=(to:Page,next=thread)=>{setKept(next&&{to,thread:next});navigate(to)}
  return <div className="view"><h1>{views[page]}</h1>
    {page==='network'?<Bus app={app} openInbox={target=>go('memory',target)} initialThread={thread}/>:
      <Team app={app} thread={thread} back={target=>go('network',target)}/>}</div>
}
