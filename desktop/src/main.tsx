import { useEffect, useLayoutEffect, useRef, useState, type CSSProperties } from 'react'
import { createRoot } from 'react-dom/client'
import { Activity, ArrowRight, Boxes, ChartNoAxesCombined, Cpu, Network, Cable, RefreshCcwDot, ChevronDown, ChevronsUpDown, CircleCheck, CircleHelp, FileDiff, FolderOpen, Gauge, GitFork, GitPullRequest, Layers3, ListTodo, Moon, PanelLeft, PanelRight, Play, Plus, RefreshCw, Search, Settings2, SlidersHorizontal, Smartphone, Square, Sun, Users, X, type LucideIcon } from 'lucide-react'
import { displayName, elapsed, nextStatus, views } from './model'
import type { Page } from './types'
import { useSpool, type App } from './useSpool'
import { Wordmark } from './Spools'
import { FleetView, UsageView } from './FleetView'
import { Agents, Community, Overview, Work } from './Overview'
import { Leader } from './Leader'
import { Live } from './Live'
import { Improve } from './Improve'
import { Sheets } from './Sheets'
import { Customize } from './Customize'
import { useLayout, type LayoutState } from './layout'
import { Mode } from './Mode'
import { Dot, IconButton, Kbd, Mark, Spin, Workers } from './ui'
import './style.css'
// These views change the base, so they come after it.
import './access-matrix.css'
import './analytics.css'
import './bus.css'
import './compute.css'
import './connections.css'
import './models.css'
import './proposals.css'
import './providers.css'
import './team.css'
import './Updates.css'

const destinations:[Page,LucideIcon][]=[['overview',Boxes],['live',Activity],['queue',ListTodo],['agents',Users],['usage',Gauge],['changes',FileDiff],['improve',GitPullRequest],['analytics',ChartNoAxesCombined],['compute',Cpu],['models',Network],['integrations',Cable],['updates',RefreshCcwDot],['community',GitFork]]
const icons=Object.fromEntries(destinations) as Record<Page,LucideIcon>
function Navigation({app,state,customize}:{app:App;state:LayoutState;customize:()=>void}){
  const {nav}=state.layout
  // A hidden page opened from search still shows where you are.
  const shown=nav.order.filter(id=>!nav.hidden.includes(id)||id===app.page)
  const q=app.snapshot?.queue
  return <nav className="rail" aria-label="Factory">
    <div className="brand"><Mark size={28}/><strong><Wordmark working={!!q?.consumer_active&&!!q.counts.running}/></strong></div>
    <button className="workspace" onClick={()=>app.open({type:'factory'})} aria-label="Switch factory" title={app.session?.file}>
      <Layers3 size={17}/><b>{app.session?displayName(app.session):'Open factory'}</b><ChevronsUpDown size={14}/></button>
    <button className="railLink command" aria-label="Search and commands" onClick={()=>app.open({type:'command'})}><Search size={17}/><span>Search</span><Kbd command>K</Kbd></button>
    <div className="navList">
      {shown.map(id=>{const Icon=icons[id];return <button className="railLink" key={id} onClick={()=>app.navigate(id)}
        aria-label={views[id]} aria-current={app.page===id?'page':undefined} title={views[id]}>
        <Icon size={17}/><span>{views[id]}</span>
        {id==='queue'&&!!q?.counts.queued&&<span className="badge">{q.counts.queued}</span>}
      </button>})}
    </div>
    <div className="push"/>
    <button className="railLink" title="Switch theme" aria-label="Switch theme" onClick={()=>app.setTheme(app.theme==='light'?state.layout.night:'light')}>
      {app.theme==='light'?<Moon size={17}/>:<Sun size={17}/>}<span>{app.theme==='light'?'Dark mode':'Light mode'}</span></button>
    <button className="railLink" aria-label="Phone" title="Phone" onClick={()=>{if(app.requireTrust())app.open({type:'phone'})}}><Smartphone size={17}/><span>Phone</span></button>
    <button className="railLink" id="customize" aria-label="Customize" title="Customize" onClick={customize}><SlidersHorizontal size={17}/><span>Customize</span></button>
    <button className="railLink" aria-label="Settings" title="Settings" onClick={()=>app.open({type:'access'})}><Settings2 size={17}/><span>Settings</span></button>
    <Mode app={app}/>
  </nav>
}
function Topbar({app,state}:{app:App;state:LayoutState}){
  const s=app.snapshot
  const active=app.working||!!s?.queue.consumer_active
  return <header className="topbar">
    <span className="railToggle"><IconButton icon={PanelLeft} text={state.mini?'Expand sidebar':'Collapse sidebar'} run={state.toggleRail}/></span>
    <h2>{views[app.page]}</h2>
    {s&&<span className="systemState" title={'Ledger checked '+elapsed(s.as_of,app.now)}>
      <Dot tone={active?'good':s.queue.paused?'warn':'dim'}/>{nextStatus(s)}</span>}
    <span className="push"/>
    <IconButton text="Refresh usage and probes" icon={RefreshCw} busy={app.refreshing} run={()=>app.pull(true)}/>
    <button className="btn" disabled={!s} onClick={()=>{if(app.requireTrust())app.open({type:'work'})}}>
      {active?<Square size={13}/>:<Play size={14}/>}{active?'Stop':s?.queue.paused?'Resume':'Run queue'}<ChevronDown size={13}/>
    </button>
    <button className="btn primary" disabled={!s} onClick={()=>{if(app.requireTrust())app.open({type:'add'})}}><Plus size={16}/>New job</button>
    <span className="divider"/>
    <IconButton icon={PanelRight} text={app.panel?'Hide leader':'Show leader'} active={app.panel} run={()=>app.setPanel(!app.panel)}/>
  </header>
}

function Welcome({app}:{app:App}){
  const challenge=app.catalog?.challenges.find(c=>c.status==='open')??app.catalog?.challenges[0]
  return <main className="welcome">
    <div className="welcomeInner">
      <div className="brand"><Mark size={34}/><strong><Wordmark height={32}/></strong></div>
      <div className="welcomeCopy"><h1>Bring your agents<br/>to the same queue.</h1>
        <p>Connect your machines and accounts. Give them a task, a budget and a test to pass.</p></div>
      <div className="welcomeOptions">
        <button onClick={()=>app.open({type:'factory'})}><Boxes/><strong>Create a factory</strong><p>Start with local models or connected subscriptions.</p><ArrowRight size={17}/></button>
        <button onClick={()=>app.navigate('community')}><GitFork/><strong>Join the project</strong><p>Pick a public scheduling challenge and contribute a test case.</p><ArrowRight size={17}/></button>
      </div>
      <div className="welcomeActions"><button className="btn primary" disabled={app.pendingOp||!challenge} onClick={()=>challenge&&app.practice(challenge.id)}><Play size={15}/>Try offline</button>
        <button className="btn" onClick={app.choose} disabled={app.pendingOp}><FolderOpen size={16}/>Open pool</button></div>
      <p className="caption">The offline example runs a real check with a bundled local worker. No account required.</p>
    </div>
  </main>
}
function Content({app,state,customize}:{app:App;state:LayoutState;customize:()=>void}){
  if(app.page==='community')return <Community app={app}/>
  if(!app.snapshot)return app.readError?<div className="view"><h2>Open a working pool</h2><p>{app.readError}</p><button className="btn" onClick={app.choose}>Open pool</button></div>:<Spin text="Reading fleet…"/>
  switch(app.page){
    case 'live':return <Live key={app.session!.token} app={app}/>
    case 'agents':return <Agents app={app}/>
    case 'queue':return <Work key="queue" app={app}/>
    case 'usage':return <UsageView key={app.session?.token} app={app}/>
    case 'analytics':case 'compute':case 'integrations':case 'models':case 'updates':
      return <FleetView key={app.session!.token+app.page} app={app}/>
    case 'changes':return <Work key="changes" app={app} changes/>
    case 'improve':return <Improve key={app.session!.token} app={app}/>
    default:{
      const {order,hidden}=state.layout.overview
      return <Overview app={app} panels={order.filter(id=>!hidden.includes(id))} customize={customize}/>
    }
  }
}
function Desktop(){
  const app=useSpool()
  const state=useLayout()
  const [editing,setEditing]=useState(false)
  const customize=()=>setEditing(true)
  const stopEditing=()=>{setEditing(false);document.getElementById('customize')?.focus()}
  const main=useRef<HTMLElement>(null)
  useEffect(()=>{main.current?.scrollTo(0,0)},[app.page])
  // Before the screen is drawn, so no key pressed on what is shown gets lost.
  useLayoutEffect(()=>{
    function keyboard(e:KeyboardEvent){
      const key=e.key.toLowerCase()
      if(e.key==='Escape'&&!app.sheet&&window.innerWidth<1140&&app.panel)app.setPanel(false)
      if(!(e.ctrlKey||e.metaKey)||e.altKey||app.sheet||!app.session)return
      if(key==='k'){e.preventDefault();app.open({type:'command'})}
      else if(key==='l'){e.preventDefault();app.setPanel(true);requestAnimationFrame(()=>document.getElementById('leader-message')?.focus())}
      else if(key==='b'){e.preventDefault();state.toggleRail()}
      else if(key==='n'){e.preventDefault();if(app.requireTrust())app.open({type:'add'})}
      else if(key===','){e.preventDefault();app.open({type:'access'})}
      else if(key==='r'){e.preventDefault();void app.pull(true)}
      else if(/^[0-9]$/.test(key)){e.preventDefault();app.navigate(destinations[(Number(key)||10)-1][0])}
    }
    window.addEventListener('keydown',keyboard);return()=>window.removeEventListener('keydown',keyboard)
  },[app,state])
  const message=app.error||app.notice
  return <Workers.Provider value={app.snapshot?.workers??{}}>
    {app.loading?<Spin text="Opening Spool…"/>:!app.session?
      app.page==='community'?<main className="publicView"><button className="link" onClick={()=>app.navigate('overview')}>← Back to Spool</button><Community app={app}/></main>:<Welcome app={app}/>:
      <div className={'shell'+(app.panel?' showLeader':'')+(state.mini?' mini':'')+(state.layout.side==='left'?' leaderLeft':'')}
        style={state.layout.leader?{'--leader':state.layout.leader+'px'} as CSSProperties:undefined}>
        <Navigation app={app} state={state} customize={customize}/>
        <div className="workbench"><Topbar app={app} state={state}/>
          {app.readError&&<button className="noticeRow warn" onClick={app.choose}>{app.readError} Choose pool <ArrowRight size={15}/></button>}
          <main ref={main}><Content app={app} state={state} customize={customize}/></main>
        </div>
        {app.panel&&<><button className="panelBackdrop" aria-label="Dismiss leader" onClick={()=>app.setPanel(false)}/><Leader key={app.session.token} app={app} state={state}/></>}
        {editing&&<Customize app={app} state={state} close={stopEditing}/>}
      </div>}
    {app.sheet&&<Sheets key={app.sheet.type} app={app} sheet={app.sheet}/>}
    {message&&!app.sheet&&<div className={'toast '+(app.error?'toastError':'')} role={app.error?'alert':'status'}>
      {app.error?<CircleHelp size={18}/>:<CircleCheck size={18}/>}<span>{message}</span>
      <IconButton icon={X} text="Dismiss" run={()=>app.tell('')}/></div>}
  </Workers.Provider>
}

createRoot(document.getElementById('root')!).render(<Desktop/>)
