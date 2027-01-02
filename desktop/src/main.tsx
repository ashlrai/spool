import { Component, memo, useEffect, useLayoutEffect, useRef, useState, type CSSProperties, type ReactNode } from 'react'
import { createRoot } from 'react-dom/client'
import { flushSync } from 'react-dom'
import { Boxes, ChevronDown, ChevronsUpDown, CircleCheck, CircleHelp, FolderOpen, GitFork, Layers3, Moon, PanelLeft, PanelRight, Play, Plus, RefreshCw, Search, Settings2, SlidersHorizontal, Smartphone, Square, Sun, X, type LucideIcon, ChevronRight } from 'lucide-react'
import { countAtWork, displayName, elapsed, failing, nextStatus, running, staleQueue, views } from './model'
import type { Page, Sheet } from './types'
import { useSpool, type App } from './useSpool'
import { Wordmark } from './Spools'
import { FleetView, UsageView } from './FleetView'
import { Community, Home, Work } from './Overview'
import { Resources, Routes, Together } from './Resources'
import { Leader, leaderPart, looking, whoAnswers } from './Leader'
import { chatStyle, LeaderOrb } from './LeaderPlace'
import { LeaderIdentity, useLeaderIdentity } from './LeaderProfile'
import { Live } from './Live'
import { Improve } from './Improve'
import { Sheets } from './Sheets'
import { BarredPage, Notices } from './Factories'
import { Customize } from './Customize'
import { numbered, textSizes, placeOf, places, railRange, tabsOf, useLayout, type Layout, type LayoutState, type Place } from './layout'
import { Resize } from './Resize'
import { Mode } from './Mode'
import { asks, want } from './Inbox'
import { useLasting, stood } from './lasting'
import { Tips } from './Tip'
import { Count, useLeaving } from './motion'
import { Pool } from './Pool'
import { commanded, shortcut, Dot, IconButton, Kbd, Mark, placeIcons, Spin, Workers } from './ui'
import { RenewalLine, UpdateFor } from './Renewal'
import './style.css'
// These views change the base, so they come after it.
import './access-matrix.css'
import './analytics.css'
import './bus.css'
import './compute.css'
import './connections.css'
import './factories.css'
import './proposals.css'
import './providers.css'
import './team.css'
import './Updates.css'

/** A fault in one part of the window leaves the others. That part starts afresh when it is to show something else. */
class Part extends Component<{of:unknown;className?:string;failed?:()=>void;children:ReactNode},{failed:boolean}>{
  state={failed:false}
  static getDerivedStateFromError(){return {failed:true}}
  componentDidCatch(){this.props.failed?.()}
  componentDidUpdate(was:{of:unknown}){if(this.state.failed&&was.of!==this.props.of)this.setState({failed:false})}
  render(){
    if(!this.state.failed)return this.props.children
    return !this.props.failed&&<div className={this.props.className}><div className="errorBox" role="alert">This part of Spool stopped, because Spool has a fault. <button className="link" onClick={()=>this.setState({failed:false})}>Open it again</button></div></div>
  }
}

function Navigation({app,state,customize}:{app:App;state:LayoutState;customize:()=>void}){
  const {nav}=state.layout,here=placeOf(app.page),s=app.snapshot,q=s?.queue,updates=s?.updates??0
  // A hidden place opened from search still shows where you are.
  const shown=nav.order.filter(id=>!nav.hidden.includes(id)||id===here)
  const atWork=s&&!staleQueue(s,app.readError)?countAtWork(s):0
  const counts:Partial<Record<Place,[number,string]>>={home:[asks(app).length,'for you'],live:[atWork,'at work'],work:[q?.counts.queued??0,'waiting']}
  const tools:[string,LucideIcon,()=>void][]=[
    ['Switch theme',app.theme==='light'?Moon:Sun,()=>app.setTheme(app.theme==='light'?state.layout.night:'light')],
    ['Phone',Smartphone,()=>{if(app.session?.changed||app.requireTrust())app.open({type:'phone'})}],
    ['Customize',SlidersHorizontal,customize],
    ['Settings'+(updates?', '+updates+(updates===1?' update':' updates')+' waiting':''),Settings2,()=>app.open({type:'access'})],
  ]
  return <nav className="rail" aria-label="Factory">
    <div className="brand"><Mark size={28}/><strong><Wordmark/></strong></div>
    <button className="workspace" onClick={()=>app.open({type:'switch'})} aria-label="Switch factory" title={app.session?.file}>
      <Layers3 size={17}/><b>{app.session?displayName(app.session):'Open factory'}</b><ChevronsUpDown size={14}/></button>
    <button className="railLink command" aria-label="Search and commands" title="Search and commands" onClick={()=>app.open({type:'command'})}><Search size={17}/><span>Search</span><Kbd command>K</Kbd></button>
    <div className="navList" style={{'--at':shown.indexOf(here!)} as CSSProperties}>
      {shown.map(id=>{const Icon=placeIcons[id],[n,what]=counts[id]??[0,''];return <button className="railLink" key={id} onClick={()=>app.navigate(tabsOf(state.layout,id)[0])}
        aria-label={places[id]} aria-current={here===id?'page':undefined} title={n?places[id]+'\n'+n+' '+what:places[id]}>
        <Icon size={17}/><span>{places[id]}</span>{n>0&&<span className={'badge'+(id==='home'?' asks':'')}><b><Count n={n}/></b><span> {what}</span></span>}
      </button>})}
    </div>
    <Pool app={app} state={state}/>
    <div className="push"/>
    <div className="railTools">{tools.map(([name,Icon,run],i)=>
      <button key={i} className="iconButton" id={i===2?'customize':undefined} aria-label={name} title={name} aria-keyshortcuts={i===3?shortcut(','):undefined} onClick={run}><Icon size={17}/>{i===3&&updates>0&&<Dot tone="blue"/>}</button>)}</div>
    <Mode app={app}/>
  </nav>
}
function Tabs({app,state}:{app:App;state:LayoutState}){
  const place=placeOf(app.page),tabs=place?tabsOf(state.layout,place,app.page):[]
  if(!place||tabs.length<2)return null
  return <nav className="tabs" aria-label={places[place]}>{tabs.map(id=>
    <button key={id} aria-current={id===app.page?'page':undefined} onClick={()=>app.navigate(id)}>{views[id]}</button>)}</nav>
}
function Topbar({app,state,leader}:{app:App;state:LayoutState;leader:()=>void}){
  const s=app.snapshot,place=placeOf(app.page)
  const active=app.working||!!s&&running(s),stale=s&&staleQueue(s,app.readError)
  const age=s&&Number.isSafeInteger(s.as_of)&&s.as_of>0&&s.as_of<=Date.now()/1000?elapsed(s.as_of,app.now):null
  return <header className="topbar">
    <span className="railToggle"><IconButton icon={PanelLeft} text={state.mini?'Expand sidebar':'Collapse sidebar'} keys="B" run={state.toggleRail}/></span>
    <h2>{place?places[place]:views[app.page]}</h2>
    {s&&<span className="systemState" title={age?(stale?'Last successful ledger read ':'Ledger checked ')+age:'Ledger read time unknown'}>
      <Dot tone={stale?'warn':failing(s)?'bad':active?'good':s.queue.paused?'warn':'dim'}/>
      {app.readError?'Ledger read unavailable':stale?'Unknown':nextStatus(s)}
      {age&&(app.readError?', last read '+age:app.now-s.as_of>60&&', read '+age)}</span>}
    <span className="push"/>
    <IconButton text="Refresh usage and probes" icon={RefreshCw} busy={app.refreshing} run={()=>app.pull(true)}/>
    <button className="btn" disabled={!s} onClick={()=>{if(active&&app.session?.changed||app.requireTrust())app.open({type:'work'})}}>
      {active?<Square size={13}/>:<Play size={14}/>}{active?'Stop':s?.queue.paused?'Resume':'Run queue'}<ChevronDown size={13}/>
    </button>
    <button className="btn primary" title="New job" aria-keyshortcuts={shortcut('N')} disabled={!s} onClick={()=>{if(app.requireTrust())app.open({type:'add'})}}><Plus size={16}/>New job</button>
    <span className="divider"/>
    <IconButton icon={PanelRight} text={state.layout.orb?'Show leader in sidebar':app.panel?'Hide leader':'Show leader'}
      keys={state.layout.orb?undefined:'L'} active={app.panel&&!state.layout.orb} run={leader}/>
  </header>
}

function Welcome({app}:{app:App}){
  return <main className="welcome">
    <div className="welcomeInner">
      <div className="brand"><Mark size={34}/><strong><Wordmark height={32}/></strong></div>
      <div className="welcomeCopy"><h1>Bring your agents<br/>to the same queue.</h1>
        <p>Connect your accounts and computers. Give them a task, a budget and a test to pass.</p></div>
      <div className="welcomeOptions" role="group" aria-label="Your factory">
        <button disabled={app.pendingOp} onClick={()=>app.open({type:'factory'})}><Boxes/><strong>Create a factory</strong><p>Start with local models or connected subscriptions.</p><ChevronRight size={16}/></button>
        <button aria-label="Open an existing factory" aria-describedby="open-factory-detail" onClick={app.choose} disabled={app.pendingOp}><FolderOpen/><strong>Open an existing factory</strong><p id="open-factory-detail">Choose its pool.json file. You still review access before agents can work.</p><ChevronRight size={16}/></button>
      </div>
      <div className="welcomeActions"><button className="btn primary" disabled={app.pendingOp} onClick={()=>app.practice()}><Play size={15}/>Try offline</button>
        <button className="btn" onClick={()=>app.navigate('community')}><GitFork size={15}/>Contribute to Spool</button></div>
      <p className="caption">The offline example runs a real check with a bundled local worker. No account required.</p>
    </div>
  </main>
}
function Content({app,state,left,customize}:{app:App;state:LayoutState;left:number;customize:()=>void}){
  if(app.page==='community')return <Community app={app}/>
  if(!app.snapshot)return app.readError?<div className="view"><h2>Open a working pool</h2><p>{app.readError}</p><button className="btn" onClick={app.choose}>Open pool</button></div>:app.readSlow?<div className="view"><h2>Still reading fleet</h2><p role="status">The fleet read has not returned. Current status is unknown; the original read is still pending.</p></div>:<Spin text="Reading fleet…"/>
  switch(app.page){
    case 'live':return <Live key={app.session!.token} app={app}/>
    case 'agents':return <Resources key={app.session!.token} app={app} state={state}/>
    case 'routes':return <Routes app={app}/>
    case 'memory':case 'network':return <Together app={app}/>
    case 'queue':return <Work key="queue" app={app}/>
    case 'usage':return <UsageView key={app.session?.token} app={app}/>
    case 'analytics':case 'spend':case 'compute':case 'integrations':case 'updates':
      return <FleetView key={app.session!.token+app.page} app={app}/>
    case 'changes':return <Work key="changes" app={app} changes/>
    case 'improve':return <Improve key={app.session!.token} app={app}/>
    default:{
      const {order,hidden}=state.layout.overview
      return <Home app={app} left={left} panels={order.filter(id=>!hidden.includes(id))} customize={customize}/>
    }
  }
}
const aside:(keyof App)[]=['sheet','panel','theme','notice']
/** No page shows what is aside, so opening a dialog or the leader draws none again. The functions of the app do not read it either. */
const View=memo(Content,(a,b)=>a.state.layout===b.state.layout&&a.left===b.left&&
  (Object.keys(b.app) as (keyof App)[]).every(key=>aside.includes(key)||typeof b.app[key]==='function'||a.app[key]===b.app[key]))
const BREAK=1800, seenKey='spool.seen'
/** When this person last did something here, and when they did before their last long break. */
function lastSeen():[number,number]{try{const [seen,left]=JSON.parse(localStorage.getItem(seenKey)??'[]');return [Number(seen)||0,Number(left)||0]}catch{return [0,0]}}
/** Since when this person was away for half an hour or more, or 0. */
function useLeft(now:number){
  // The clock of the app draws it. A new state here would redraw in the middle of a key press, and lose it.
  const mark=useRef<[number,number]>(null)
  const [seen,left]=mark.current??=lastSeen()
  useEffect(()=>{
    const here=()=>{
      const at=Date.now()/1000,[seen,left]=mark.current!
      if(at-seen<30)return
      mark.current=[at,seen&&at-seen>BREAK?seen:left]
      try{localStorage.setItem(seenKey,JSON.stringify(mark.current))}catch{/* Private storage can be full or disabled. */}
    }
    const signs=['pointermove','pointerdown','keydown']
    signs.forEach(e=>window.addEventListener(e,here));return()=>signs.forEach(e=>window.removeEventListener(e,here))
  },[])
  return seen&&now-seen>BREAK?seen:left
}
/** How large both sides are and where the leader floats, as far as this person chose it. */
const placed=({leader,wide,tall,low,spot,orbSpot,orbSize}:Layout)=>({'--orb-size':orbSize+'px',...wide&&{'--wide':wide+'px'},...leader&&{'--leader':leader+'px'},...tall&&{'--tall':tall+'px'},...low&&{'--low':low+'px'},...spot&&{'--x':spot[0]+'px','--y':spot[1]+'px'},
  ...orbSpot&&{'--orb-x':orbSpot[0]+'px','--orb-y':orbSpot[1]+'px'}}) as CSSProperties
function Desktop(){
  const state=useLayout()
  const {orb,side}=state.layout,app=useSpool(!orb&&window.innerWidth>=1140),identity=useLeaderIdentity()
  const left=useLeft(app.now)
  const [editing,setEditing]=useLasting('customize',false)
  const customize=()=>setEditing(true)
  const [sheet,leaves]=useLeaving(app.sheet)
  const stopEditing=()=>{setEditing(false);document.getElementById('customize')?.focus()}
  // In a small window it lies over the page, so the focus goes into it and back to its button.
  const [carry,setCarry]=useState<{map:string;says:string}|null>(null)
  const showLeader=()=>{
    const item=looking(app)
    if(item)setCarry(item)
    // A modal dialog keeps the rest of the page from the keyboard, so it closes and the item stays.
    if(app.sheet)flushSync(()=>app.close())
    return (leaderPart(app,'leader-message')??document.querySelector<HTMLElement>('.leader'))?.focus()
  }
  const focusOrb=()=>document.getElementById('leader-orb')?.focus()
  const hideLeader=()=>{
    setCarry(null)
    if(orb){flushSync(()=>app.setPanel(false));focusOrb()}
    else{flushSync(()=>app.setPanel(false));document.querySelector<HTMLButtonElement>('.topbar button[aria-label="Show leader"]')?.focus()}
  }
  const dockLeader=()=>{
    flushSync(()=>{
      state.change(orb?{orb:false,side:side==='float'?'right':side}:{orb:true})
      app.setPanel(orb)
    })
    if(orb)(document.getElementById('leader-message')??document.querySelector<HTMLElement>('.leader'))?.focus()
    else focusOrb()
  }
  const main=useRef<HTMLElement>(null)
  useEffect(()=>{main.current?.scrollTo(0,0)},[app.page])
  // Before the screen is drawn, so no key pressed on what is shown gets lost.
  useLayoutEffect(()=>{
    function leaderKey(e:KeyboardEvent){
      if(e.key.toLowerCase()!=='l'||!commanded(e)||e.altKey||!app.session)return
      // Capture, so a dialog that stops other keys still lets the leader open.
      e.preventDefault();showLeader()
    }
    function keyboard(e:KeyboardEvent){
      const key=e.key.toLowerCase()
      if(e.key==='Escape'&&!e.defaultPrevented&&!app.sheet&&(orb||window.innerWidth<1140)&&app.panel)hideLeader()
      if(!commanded(e)||e.altKey||app.sheet||!app.session||key==='l')return
      if(/^[-+=]$/.test(key)){
        e.preventDefault()
        const next=textSizes[textSizes.findIndex(([size])=>size===app.textSize)+(key==='-'?-1:1)]
        if(next)app.setTextSize(next[0])
      }
      else if(key==='k'){e.preventDefault();app.open({type:'command'})}
      else if(key==='j'){e.preventDefault();whoAnswers(app)}
      else if(key==='b'){e.preventDefault();state.toggleRail()}
      else if(key==='n'){e.preventDefault();if(app.requireTrust())app.open({type:'add'})}
      else if(key===','){e.preventDefault();app.open({type:'access'})}
      else if(key==='r'){e.preventDefault();void app.pull(true)}
      else if(numbered[Number(key)-1]){e.preventDefault();app.navigate(numbered[Number(key)-1])}
    }
    window.addEventListener('keydown',leaderKey,true)
    window.addEventListener('keydown',keyboard)
    return()=>{window.removeEventListener('keydown',leaderKey,true);window.removeEventListener('keydown',keyboard)}
  },[app,state])
  // A row of the item in the menu bar opens its place here.
  useEffect(()=>{
    function go(e:Event){
      const {page,sheet,factory,ask}=(e as CustomEvent<{page?:Page;sheet?:Sheet;factory?:string;ask?:string}>).detail
      if(factory)void app.openFactory(factory)
      else if(page){app.navigate(page);if(ask)want(ask)}
      else if(sheet&&(sheet.type!=='job'||app.requireTrust()))app.open(sheet)
    }
    window.addEventListener('spool-open',go);return()=>window.removeEventListener('spool-open',go)
  },[app])
  const message=app.error||app.notice
  return <LeaderIdentity.Provider value={identity}><Workers.Provider value={app.snapshot?.workers??{}}>
    {app.loading?<Spin text="Opening Spool…"/>:!app.session&&app.barred?<BarredPage app={app}/>:!app.session?
      app.page==='community'?<main className="publicView"><button className="link" onClick={()=>app.navigate('overview')}>← Back to Spool</button><Community app={app}/></main>:<Welcome app={app}/>:
      <div className={'shell'+(app.panel?' showLeader':'')+(state.mini?' mini':'')+(orb?' leaderFloat leaderUndocked':({right:'',left:' leaderLeft',bottom:' leaderBottom',float:' leaderFloat'})[side])}
        style={{...placed(state.layout),...chatStyle(state.layout)}}>
        <Navigation app={app} state={state} customize={customize}/>
        <Resize name="Resize sidebar" of=".rail" variable="--wide" range={railRange} most={.3} usual={210} width={state.layout.wide} grows={1}
          save={wide=>state.change({wide})} folded={state.mini} fold={away=>state.change({rail:away?'mini':'open'})}/>
        <div className="workbench"><Topbar app={app} state={state} leader={orb?dockLeader:app.panel?hideLeader:showLeader}/>
          <Notices app={app}/>
          <Tabs app={app} state={state}/>
          <main ref={main}><RenewalLine app={app}/>
            <Part of={app.session.token+app.page} className="view"><View app={app} state={state} left={left} customize={customize}/></Part></main>
        </div>
        {app.panel&&<button className="panelBackdrop" aria-label="Dismiss leader" onClick={hideLeader}/>}
        <Part of={app.session.token} className="leader"><Leader key={app.session.file} app={app} state={state} close={hideLeader} dock={dockLeader} carry={carry} drop={()=>setCarry(null)}/></Part>
        {orb&&!app.panel&&<LeaderOrb state={state} open={showLeader}/>}
        {editing&&<Customize app={app} state={state} close={stopEditing}/>}
      </div>}
    {sheet&&<div className={leaves?'leaving':undefined}>
      <Part of={sheet} failed={()=>{app.close();app.report('This dialog stopped, because Spool has a fault.')}}><Sheets key={sheet.type} app={app} sheet={sheet}/></Part></div>}
    {message&&!app.sheet&&<div className={'toast '+(app.error?'toastError':'')} role={app.error?'alert':'status'}>
      {app.error?<CircleHelp size={18}/>:<CircleCheck size={18}/>}<span>{message}</span>
      <UpdateFor app={app} why={app.error}/><IconButton icon={X} text="Dismiss" run={()=>app.tell('')}/></div>}
  </Workers.Provider></LeaderIdentity.Provider>
}

const fault=(error:unknown)=>{
  console.error(error)
  // What an older version kept may not fit this one. A reload starts without it.
  if(stood)location.reload()
}
createRoot(document.getElementById('root')!,{onUncaughtError:fault,onCaughtError:fault}).render(<><Desktop/><Tips/></>)
