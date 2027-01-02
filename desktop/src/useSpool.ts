import { useCallback, useEffect, useMemo, useRef, useState } from 'react'
import { textSizes, type TextSize, type Theme } from './layout'
import { dispatch } from './dispatch'
import { arrived, chosenIn, forget, stood, useLasting } from './lasting'
import { useRenewal } from './Renewal'
import { useComputers } from './useReport'
import { chooser, closed, follow } from './changed'
import type { Access, Asked, Barred, Carried, Catalog, Control, Draft, Factory, FactoryRow, History, LeadFocus, Maintenance, Opened, Operation, Outside, ReportedCloud, Page, Setup, Sheet, Snapshot, Turn, Workspace, Yes } from './types'
import { leaderRouting, learnNames, ownName, workerName } from './model'
import { reportedCloudWorking } from './reportedCloud'

const seconds=()=>Math.floor(Date.now()/1000)
/** The time, every second. Only what counts seconds asks for it, as all of it is drawn again each time. */
export function useSeconds(every=1000){
  const [now,setNow]=useState(seconds)
  useEffect(()=>{
    const look=()=>{if(!document.hidden)setNow(seconds())}, timer=setInterval(look,every)
    document.addEventListener('visibilitychange',look)
    return()=>{clearInterval(timer);document.removeEventListener('visibilitychange',look)}
  },[every])
  return now
}
/** Whether two answers say the same. */
const same=(a:unknown,b:unknown):boolean=>a===b||!!a&&!!b&&typeof a==='object'&&typeof b==='object'&&Object.keys(a).length===Object.keys(b).length&&
  Object.entries(a).every(([key,value])=>same(value,(b as Record<string,unknown>)[key]))
const errorText=(e:unknown)=>e instanceof Error ? e.message : String(e)
type Last={session:Workspace;snapshot:Snapshot}
type HomeResults={page:'changes'|'queue';since:number;through:number;left:boolean;pool:string}
/** Only the time window goes through a reload of this view. The jobs come from the factory. */
function startPage(last:Last|null):Page|HomeResults{
  const row=window.history.state?.homeResults
  return last&&row?.pool===last.snapshot.pool_sha256&&(row.page==='queue'||row.page==='changes')&&
    Number.isFinite(row.since)&&Number.isFinite(row.through)?row:'overview'
}
const lastKey='spool.last'
/** The factory as it stood here last. It is there at once, while the engine still starts. Another version of Spool may read it
    differently, and one that broke the start may not do so again, so each is used once and only by the version that kept it. */
function takeLast():Last|null{
  try{
    const {of,...last}=JSON.parse(localStorage.getItem(lastKey)??'') as Last&{of:string}
    return of===import.meta.url?last:null
  }catch{return null}finally{localStorage.removeItem(lastKey)}
}
function keepLast(session:Workspace,snapshot:Snapshot){
  // Of what is over only what a list shows, so that ten thousand jobs have room. Without the counts all is asked for again.
  const jobs=snapshot.queue.jobs.map(j=>{
    const {id,status,writer,units,notes,reason,updated_at,submitted_ns,pool_sha256,piece}=j
    return closed.includes(status)?{id,status,writer,units,notes,reason,updated_at,submitted_ns,pool_sha256,piece}:j
  })
  try{localStorage.setItem(lastKey,JSON.stringify({of:import.meta.url,session,snapshot:{...snapshot,queue:{...snapshot.queue,all_counts:{},pieces:0,jobs}}}))}catch{/* Too much, or no room. The next start waits for the engine. */}
}
/** The order of leaders that this person chose for a factory. */
function routeOf(of:Workspace):string[]|null{
  try{
    const list=JSON.parse(chosenIn('route',of)??'null')
    return Array.isArray(list)&&list.every(x=>typeof x==='string')?list:null
  }catch{return null}
}
/** What this person let the leader know of a session outside Spool. */
function carriedOf(of:Workspace):Carried|null{
  try{return JSON.parse(chosenIn('carried',of)??'null') as Carried|null}catch{return null}
}
/** After a day it is old, also where the window stays open. */
const ofToday=(said:Carried|null)=>said&&seconds()-said.at<86400?said:null
const emptyHistory: History = {turns:[],unreadable:0}

// An offline snapshot can update the queue while a live probe is in progress.
// Keep a brief record of fresh probe evidence, with its original timestamp.
function retainProbes(now: Snapshot, prev: Snapshot|null) {
  if(!prev || prev.pool_sha256!==now.pool_sha256 || now.live || prev.all_in!==now.all_in)return now
  for(const [id,worker] of Object.entries(now.workers)){
    const old=prev.workers[id]?.observation
    if(old&&old.checked_at>now.as_of-90)worker.observation=old
  }
  // What the probe said of an account holds as long as that of its workers.
  for(const account of now.accounts??[]){
    const old=prev.accounts?.find(a=>a.id===account.id)
    if(old&&(account.state==='unchecked'||old.state==='signed_out')&&account.workers.some(id=>now.workers[id]?.observation))account.state=old.state
  }
  return now
}

export function useSpool(initialPanel=window.innerWidth>=1140){
  const [last]=useState(takeLast)
  // It opens the factory of last time, so everything else waits for its answer.
  const [opened]=useState(()=>dispatch<Opened>('',{op:'bootstrap'}))
  const [session,setSession]=useState(last?.session??null)
  const [loading,setLoading]=useState(!last)
  // The factory that waits until Spool may read it, and what asks for it again.
  const [barred,setBarred]=useState<{of:Barred;again:Operation}|null>(null)
  const [catalog,setCatalog]=useState<Catalog|null>(null)
  const [snapshot,setSnapshot]=useState(last?.snapshot??null)
  const computers=useComputers(session,snapshot)
  // Cached Home is a display convenience, not a fresh account selection for local notes.
  const [confirmedToken,setConfirmedToken]=useState('')
  const [readBinding,setReadBinding]=useState<{token:string;pool:string}|null>(null)
  learnNames(snapshot)
  const [history,setHistory]=useState<History>(emptyHistory)
  const [sheet,setSheet]=useState<Sheet|null>(null)
  const [route,setRoute]=useLasting<Page|HomeResults>('page',startPage(last))
  const page=typeof route==='string'?route:route.page, results=typeof route==='string'?null:route
  useEffect(()=>{
    if(!results&&!window.history.state?.homeResults)return
    try{window.history.replaceState({...window.history.state,homeResults:results},'')}catch{/* A webview may not keep history. */}
  },[results])
  const [panel,setPanel]=useLasting('panel',initialPanel)
  const [theme,setTheme]=useState<Theme>(()=>{
    const saved=localStorage.getItem('theme')
    if(saved==='light'||saved==='dim'||saved==='dark')return saved
    return window.matchMedia('(prefers-color-scheme: dark)').matches?'dim':'light'
  })
  const [textSize,setTextSize]=useState<TextSize>(()=>textSizes.find(([size])=>String(size)===localStorage.getItem('textSize'))?.[0]??100)
  const [notice,setNotice]=useState('')
  const [outside,setOutside]=useState<Outside[]>([])
  const [cloudReports,setCloudReports]=useState<ReportedCloud[]>([])
  const cloudRead=useRef({turn:0,poll:0,pending:false,after:0})
  const [told,setCarried]=useState(()=>last&&carriedOf(last.session)),carried=ofToday(told)
  const [error,setError]=useState('')
  const [readError,setReadError]=useState('')
  const [readSlow,setReadSlow]=useState(false)
  const now=useSeconds(10_000)
  const [working,setWorking]=useState(false)
  const [refreshing,setRefreshing]=useState(false)
  const [chosen,setChosen]=useState(()=>last&&routeOf(last.session))
  const [pending,setPending]=useState<{id:string;message:string;at:number;of?:Asked;file?:string}|null>(null)
  const [sending,setSending]=useState(false)
  const [query,setQuery]=useLasting(results?'home.query':'query','')
  const [pendingOp,setPendingOp]=useState(false)
  const active=useRef(last?.session.token??'')
  const epoch=useRef(0)
  const firstRead=useRef(-1)
  const inAction=useRef(false),pressed=useRef(new Set<string>()).current,waits=useRef({turns:0,signIn:false}).current
  const [signingIn,setSigningIn]=useState(false)
  const choices=useRef<Promise<unknown>>(Promise.resolve())
  const refreshingRef=useRef(false)
  const workingRef=useRef(false)
  const asking=useRef(false)
  const lastLive=useRef(0)
  const latest=useRef(snapshot),asks=useRef(chooser()).current
  useEffect(()=>{latest.current=snapshot},[snapshot])
  useEffect(()=>{if(snapshot?.inbox)arrived(session?.file,snapshot.inbox.entries)},[snapshot,session?.file])
  const token=session?.token??''
  const leaders=useMemo(()=>snapshot?leaderRouting(snapshot,chosen):[],[snapshot,chosen])
  const call=useCallback(async<T,>(request:Operation)=>{await opened.catch(()=>null);return dispatch<T>(token,request)},[opened,token])
  const report=useCallback((e:unknown)=>{setNotice('');setError(errorText(e))},[])
  const tell=useCallback((txt:string)=>{setError('');setNotice(txt)},[])
  const renewal=useRenewal(loading,!loading&&(!session||!!snapshot||!!readError),tell,report)
  const navigate=useCallback((to:Page|HomeResults,text='')=>{setRoute(to);setSheet(null);setQuery(text)},[])
  const close=useCallback(()=>{setSheet(null)},[])
  const open=useCallback((value:Sheet)=>{setError('');setSheet(value)},[])

  // Dim is a shade of dark, so every existing dark rule applies to both.
  useEffect(()=>{
    const root=document.documentElement
    root.dataset.theme=theme==='light'?'light':'dark';root.dataset.shade=theme==='dim'?'dim':''
    localStorage.setItem('theme',theme)
  },[theme])
  // The window enlarges all of it, as a browser does with a page. It begins at 100.
  const drawn=useRef<TextSize>(100)
  useEffect(()=>{
    localStorage.setItem('textSize',String(textSize))
    if(drawn.current!==textSize){drawn.current=textSize;void dispatch('',{op:'textSize',percent:textSize}).catch(()=>undefined)}
  },[textSize])
  useEffect(()=>{if(notice){const t=setTimeout(()=>setNotice(''),4400);return()=>clearTimeout(t)}},[notice])

  // Only actual Workspace receipts for the selected token can affect the local notes binding.
  // A passive trusted receipt does not re-authorize a previously invalidated binding.
  const observeFactsWorkspace=useCallback((ws:Workspace,selected=false)=>{
    if(ws.token!==active.current)return
    if(selected||!ws.access.trusted){setConfirmedToken(selected&&ws.access.trusted?ws.token:'');setReadBinding(null)}
  },[])
  const select=useCallback((ws:Workspace,reset=true)=>{
    epoch.current++
    active.current=ws.token
    setSession(ws);setBarred(null);observeFactsWorkspace(ws,true)
    setError('');setReadError('');setReadSlow(false);setNotice('')
    setSheet(null);setSnapshot(null);setHistory(emptyHistory);setChosen(routeOf(ws));setCarried(carriedOf(ws))
    lastLive.current=0
    if(reset){forget();navigate('overview')}
  },[navigate,observeFactsWorkspace])
  const show=useCallback((said:Opened,again?:Operation)=>{
    if(!said||!('barred' in said)){if(said)select(said,again?.op!=='bootstrap'||!stood);return}
    setBarred({of:said.barred,again:again??{op:'openFactory',id:said.barred.id}})
    // Where nobody chose it just now, a dialog that they opened meanwhile stays.
    if(!again)setSheet(null)
  },[select])
  // It opens by itself as soon as it can be read. A person may go elsewhere meanwhile.
  useEffect(()=>{
    if(!barred)return
    const {of,again}=barred
    let timer:ReturnType<typeof setTimeout>,done=false
    const look=async()=>{
      const said=await dispatch<Opened>(active.current,again).catch(errorText)
      if(done)return
      if(typeof said==='string'){setBarred(null);report(said)}
      else if(said&&'barred' in said&&same(said.barred,of))wait()
      else if(!said||'token' in said&&said.token===active.current){if(said)observeFactsWorkspace(said);setBarred(null)}
      else show(said,again)
    }
    const wait=()=>{timer=setTimeout(look,1000)}
    wait()
    return()=>{done=true;clearTimeout(timer)}
  },[barred,show,report,observeFactsWorkspace])
  useEffect(()=>{
    let mounted=true
    opened.then(ws=>{
      if(!mounted)return
      if(ws&&'barred' in ws){setSession(null);setConfirmedToken('');show(ws,{op:'bootstrap'})}
      else if(ws&&ws.token!==last?.session.token)select(ws,!stood)
      else {setSession(was=>same(was,ws)?was:ws);if(ws)observeFactsWorkspace(ws,true);else setConfirmedToken('')}
    }).catch(report).finally(()=>{if(mounted)setLoading(false)})
    return()=>{mounted=false}
  },[last,opened,select,show,report,observeFactsWorkspace])
  const readCatalog=useCallback(async()=>{
    const list=await dispatch<Catalog>('',{op:'catalog'})
    setCatalog(list)
    return list.challenges
  },[])
  const cases=!catalog&&(page==='community'||sheet?.type==='case')
  useEffect(()=>{if(cases)void readCatalog().catch(report)},[cases,readCatalog,report])
  // What the person does in other tools changes nothing here, so no error of it is worth a word.
  const lookOutside=useCallback(async(on?:boolean)=>{
    const read=cloudRead.current
    const turn=on===undefined?read.turn:++read.turn,poll=++read.poll
    if(on!==undefined){
      // An explicit switch clears owner assertions now, not after a slow request.
      read.pending=true;read.after=seconds();setCloudReports([])
    }
    try{
      const said=await call<{on:boolean;sessions:Outside[];reported_cloud?:unknown}|null>({op:'outside',...(on===undefined?{}:{on})}),found=said?.sessions??[]
      setOutside(was=>same(was,found)?was:found)
      if(turn===read.turn&&(on!==undefined||!read.pending&&poll===read.poll)){
        if(said?.on===false){read.after=seconds();if(on===undefined)read.turn++}
        const reports=said?.on&&on!==false?reportedCloudWorking(said.reported_cloud,seconds()).filter(r=>r.observed_at>read.after):[]
        setCloudReports(was=>same(was,reports)?was:reports)
      }
      return !!said?.on
    }finally{
      // Invalidate ordinary polls that began during the switch, even on error.
      if(on!==undefined&&turn===read.turn){read.turn++;read.pending=false}
    }
  },[call])
  useEffect(()=>{
    if(!token)return
    const look=()=>{if(!document.hidden)void lookOutside().catch(()=>undefined)},timer=setInterval(look,10_000)
    look()
    return()=>clearInterval(timer)
  },[token,lookOutside])
  const kept=useRef(0)
  useEffect(()=>{
    if(!session||!snapshot||seconds()-kept.current<60)return
    kept.current=seconds();keepLast(session,snapshot)
  },[session,snapshot])

  // When the conversation was last read, and whether a turn in it had not ended then.
  const heard=useRef({at:0,open:false})
  const pullHistory=useCallback(async()=>{
    if(!session?.access.trusted)return
    // The pool file changed while the leader answered. Who asks for that factory now reads it soon.
    if(active.current!==token){heard.current.at=0;return}
    const generation=epoch.current
    heard.current.at=seconds()
    const updated=await call<History>({op:'history'})
    if(epoch.current!==generation)return
    heard.current.open=updated.turns.some(t=>t.status==='running')
    setHistory(was=>same(was,updated)?was:updated)
  },[call,session,token])
  // Nobody waits for a live check that the timer began. If it fails, the age of the last one says enough.
  const pull=useCallback(async(refresh=false,asked=true)=>{
    if(!session||active.current!==token)return
    const generation=epoch.current
    if(refresh){
      if(!session.access.trusted){open({type:'access'});return}
      if(refreshingRef.current)return
      refreshingRef.current=true;setRefreshing(true)
      lastLive.current=seconds()
    }
    // Tell the person when the first reading is unusually slow without
    // timing out the underlying invocation or starting another read.
    const slow=!refresh&&!latest.current?setTimeout(()=>{
      if(generation===epoch.current&&!latest.current)setReadSlow(true)
    },30_000):undefined
    try{
      const since=asks.since(latest.current)
      const result=await call<Snapshot>({op:'snapshot',refresh,since})
      if(generation!==epoch.current)return
      asks.came(since,result.queue)
      const shown=latest.current
      setSnapshot(prev=>{
        if(prev&&prev.as_of>result.as_of)return prev
        const queue=since&&prev?follow(prev.queue,result.queue):result.queue
        const next=retainProbes({...result,queue},prev)
        // Most readings say what the last one did, and nothing is drawn for those.
        if(!prev||!same({...prev,as_of:0},{...next,as_of:0}))return next
        prev.as_of=next.as_of
        return prev
      })
      // Do not qualify a cached, newer snapshot from an older response.
      if(!shown||shown.as_of<=result.as_of)setReadBinding(was=>was?.token===token&&was.pool===result.pool_sha256?was:{token,pool:result.pool_sha256})
      setReadError('')
    }catch(e){
      if(generation!==epoch.current)return
      if(refresh){if(asked)report(e);return}
      // A failed read is already known even when recovery cannot answer yet.
      setReadError(errorText(e))
      // Its pool file may have changed. Then the factory stays open with the new version.
      const now=await dispatch<Opened>('',{op:'bootstrap'}).catch(errorText)
      if(generation!==epoch.current)return
      if(now&&typeof now==='object'&&'barred' in now)show(now,{op:'bootstrap'})
      else if(now&&typeof now==='object'&&now.token!==token)select(now,false)
      else {
        if(now&&typeof now==='object')observeFactsWorkspace(now)
        setReadError(typeof now==='string'?now:errorText(e))
      }
    }finally{
      if(slow!==undefined){clearTimeout(slow);if(generation===epoch.current)setReadSlow(false)}
      if(refresh){refreshingRef.current=false;setRefreshing(false)}
    }
  },[call,session,token,asks,open,report,select,show,observeFactsWorkspace])
  useEffect(()=>{
    if(!session)return
    let done=false
    let timer:ReturnType<typeof setTimeout>
    let checking=false
    async function tick(){
      if(done||checking)return
      clearTimeout(timer)
      checking=true
      // A WebView can start hidden; read the selected factory once even then.
      // Afterwards hidden windows still do not poll or make live probes.
      if(!document.hidden||(!latest.current&&firstRead.current!==epoch.current)){
        firstRead.current=epoch.current
        await pull()
        if(!done && !document.hidden && session?.access.autoRefresh && !workingRef.current && seconds()-lastLive.current>=60)void pull(true,false)
        // The leader also speaks at night, to a phone and in a terminal. If this fails, what was read before stays.
        if(!done&&!document.hidden&&!asking.current&&(heard.current.open||seconds()-heard.current.at>=60))void pullHistory().catch(()=>undefined)
      }
      checking=false
      if(!done)timer=setTimeout(tick,asks.wait(workingRef.current||asking.current))
    }
    const visible=()=>{if(!document.hidden)void tick()}
    void tick()
    void pullHistory().catch(report)
    document.addEventListener('visibilitychange',visible)
    return()=>{done=true;clearTimeout(timer);document.removeEventListener('visibilitychange',visible)}
  },[session,asks,pull,pullHistory,report])

  const perform=useCallback(async(fn:()=>Promise<void>)=>{
    if(inAction.current)return
    inAction.current=true
    setPendingOp(true);setError('')
    try{await fn()}catch(e){report(e)}finally{inAction.current=false;setPendingOp(false)}
  },[report])
  /** A sign-in waits for this person in a window of its own, so nothing else here waits for it. */
  const signIn=async(fn:()=>Promise<void>)=>{
    if(waits.signIn)return
    waits.signIn=true;setSigningIn(true);setError('')
    try{await fn()}catch(e){report(e)}finally{waits.signIn=false;setSigningIn(false)}
  }
  const requireTrust=()=>{
    if(!session?.access.trusted){open({type:'access'});return false}
    return true
  }
  const choose=()=>perform(async()=>show(await call<Opened>({op:'choose'})))
  const openFactory=(id:string)=>perform(async()=>show(await call<Opened>({op:'openFactory',id})))
  const nameFactory=(id:string,name:string,done:(list:FactoryRow[])=>void)=>perform(async()=>{
    const list=await call<FactoryRow[]>({op:'nameFactory',id,name}),open=list.find(row=>row.open)
    if(open)setSession(ws=>ws&&{...ws,name:open.name})
    done(list)
  })
  const dismissFactory=(id:string)=>perform(async()=>{await call({op:'dismissFactory',id});await pull()})
  const allow=()=>perform(async()=>{
    select(await call<Workspace>({op:'allow'}),false);tell('This version may do what the last one could.')
  })
  const practice=(challenge?:string)=>perform(async()=>{
    // Read on demand so a failed read never disables Try offline.
    if(challenge===undefined){
      const rows=catalog?.challenges.length?catalog.challenges:await readCatalog()
      challenge=(rows.find(c=>c.status==='open')??rows[0])?.id
      if(!challenge)throw Error('No offline examples found. Try again.')
    }
    const ws=await call<Workspace>({op:'practice',challenge})
    select(ws);tell('Practice case verified locally. Open Work, then Changes, to inspect the result.')
  })
  const create=(factory:Factory)=>perform(async()=>{
    const setup=await call<Setup|null>({op:'create',factory})
    if(setup){select(setup.workspace);open({type:'setup',setup})}
  })
  const settings=(access:Access)=>perform(async()=>{
    const ws=await call<Workspace>({op:'settings',access})
    select(ws,false);tell('Factory settings saved on this device.')
  })
  const configureMaintenance=(policy:Maintenance|null)=>perform(async()=>{
    const ws=await call<Workspace>({op:'maintenance',policy})
    select(ws,false)
    tell(policy?'Automatic maintenance authorized for this factory.':'Automatic maintenance disabled.')
  })
  const monitorUsage=(request:Extract<Operation,{op:'grokMonitor'|'grantMonitor'}>)=>perform(async()=>{
    if(!requireTrust())return
    const ws=await call<Workspace>(request)
    if(active.current!==token||ws.token!==token)return
    observeFactsWorkspace(ws);setSession(ws)
    const meter=request.op==='grokMonitor'?'Grok':ownName(request.source)+' grant'
    tell(request.bindingSha256?'Watching the reviewed '+meter+' meter on this Mac.':meter+' monitoring stopped.')
  })
  const preview=(op:Extract<Operation,{op:'prepare'|'chooseTeamMission'}>|{op:'firstMission'|'chooseMission'},onReady?:()=>void)=>perform(async()=>{
    if(!requireTrust())return
    const draft=await call<Draft|null>(op)
    if(draft){onReady?.();open({type:'draft',draft})}
  })
  const submit=(draft:Draft,id:string,priority:number)=>perform(async()=>{
    const result=await call<{duplicate?:boolean}>({op:'submit',draft:draft.token,id,priority})
    await pull();navigate('queue')
    tell(result.duplicate?'This job is already in the queue.':'Job added to the queue.')
  })
  /** What stops something waits for nothing else that is under way, nor for a yes to a new version of the pool. The same press twice is one. */
  const control=async(action:Control,id?:string)=>{
    const from=sheet,press=action+' '+id
    const stops=/^(pause|checkpoint|drain|handsStop)$/.test(action)
    if(!(stops&&session?.changed)&&!requireTrust()||pressed.has(press))return
    pressed.add(press);setError('')
    try{
      const told=await call<{cancels?:string}|null>({op:'control',action,id});await pull()
      // Only what it was pressed in, not what somebody opened meanwhile.
      setSheet(now=>now===from?null:now)
      tell(({pause:'New work is paused. Jobs at work go on.',resume:'New work may start again.',again:'It goes on with the options and the time it had.',checkpoint:'The queue stops once the agents have answered.',drain:'The queue stops once the jobs at work are done.',retry:'The job is in the queue again.',cancel:told?.cancels?'The job is cancelled once its agent has ended.':'Job cancelled.',
        handsStop:'Agents can no longer use apps.',handsResume:'Agents may use their apps again.'})[action])
    }catch(e){report(e)}finally{pressed.delete(press)}
  }
  const turn=(id:string,on:boolean)=>{
    if(!requireTrust())return
    // Shown at once. The snapshot after the last of them confirms it, or puts it back.
    setSnapshot(s=>s&&{...s,workers:{...s.workers,[id]:{...s.workers[id],off:!on}}})
    waits.turns++
    return choices.current=choices.current.then(()=>call({op:'switch',worker:id,on}))
      .then(()=>tell(workerName(id)+(on?' is on. It can get work again.':' is off. It gets no new jobs.')),report).then(()=>{if(!--waits.turns)return pull()})
  }
  /** Without accounts it is for the whole pool. It says whether the choice was saved. */
  const mayUse=async(accounts:string[],how:string)=>{
    if(!requireTrust())return false
    // One after the other, because somebody who goes down the list is faster than the engine, and each choice counts.
    const saved=choices.current.then(()=>call({op:'mayUse',accounts,how})).then(()=>{setError('');return true},e=>{report(e);return false})
    await (choices.current=saved.then(()=>pull()))
    return saved
  }
  /** Without a yes it ends. */
  const leftovers=(yes?:Yes)=>perform(async()=>{
    if(!requireTrust())return
    try{await call({op:'leftovers',yes});if(yes)close()}finally{await pull()}
  })
  async function work(jobs:number|null,duration:number,keep:boolean){
    if(!requireTrust()||workingRef.current)return
    setError('');close();setWorking(true);workingRef.current=true
    try{
      const op=call<{finished:number}>({op:'work',...(jobs===null?{}:{jobs}),seconds:duration,keep})
      void pull()
      const result=await op
      tell(keep?'The queue runs until you stop it.':'Queue stopped, '+result.finished+' finished')
    }catch(e){report(e)}finally{setWorking(false);workingRef.current=false;await pull()}
  }
  function saveRouting(list:string[]){
    localStorage.setItem('route:'+session?.file,JSON.stringify(list));setChosen(list);close()
  }
  /** From the next question on the leader knows this, or no longer. */
  function carry(of:Pick<Carried,'tool'|'text'>|null){
    const next=of&&{...of,at:seconds()}
    if(next)localStorage.setItem('carried:'+session?.file,JSON.stringify(next));else localStorage.removeItem('carried:'+session?.file)
    setCarried(next)
  }
  const leadFirst=(id:string)=>{saveRouting([id,...leaders.filter(x=>x!==id)].slice(0,16));tell(workerName(id)+' is asked first.')}
  async function ask(message:string,context:boolean,{resume,review,of,map}:{resume?:string;review?:{id:string;focus:LeadFocus};of?:Asked;map?:string}={}){
    const focus=review?.focus
    if(!requireTrust()||asking.current)return false
    const resources=of?[of.worker]:leaders
    if(!resume&&!resources.length){open({type:'route'});return false}
    if(!resume&&(!message.trim()||new TextEncoder().encode(message).length>8192)){report('Enter a message of up to 8,192 bytes.');return false}
    const id=resume??review?.id??'lead-'+crypto.randomUUID()
    // A focused answer may quote an inbox message. Its audience was
    // authorized only for that question, even if routing stays the same.
    const prior:Extract<Operation,{op:'lead'}>['history']=context&&!focus?history.turns.filter(t=>!t.focus&&t.status==='verified'&&t.answer&&t.message).slice(0,4).reverse()
      .flatMap(t=>[{role:'user',text:t.message},{role:'assistant',text:t.answer!,...(t.quoted?{quoted:true as const}:{})}]):[]
    while(new TextEncoder().encode(JSON.stringify(prior)).byteLength>42000)prior.splice(0,2)
    // The person has read this before, so it counts as their own words.
    const still=ofToday(carried)
    if(still&&!focus)prior.unshift({role:'user',text:`I worked on this in ${still.tool} until now. This is how things stand there:\n\n${still.text}`})
    setError('');setPending({id,message,at:Date.now(),of,file:session?.file});setSending(true);asking.current=true
    try{
      const turn=await call<Turn>(resume?{op:'resumeLead',id}:{op:'lead',id,message,resources,pick:of?.pick,history:prior,...(focus?{focus}:{}),...(map?{map}:{})})
      if(focus&&(turn.id!==id||turn.focus?.id!==focus.id||!turn.status))throw Error('Leader receipt could not be matched.')
      if(turn.status!=='verified'&&turn.status!=='map')tell('Leader turn '+turn.status+'. Review its receipt before continuing.')
      await pullHistory().catch(report)
      return true
    }catch(e){report(e);await pullHistory().catch(()=>undefined);return false}
    finally{setSending(false);setPending(null);asking.current=false;void pull()}
  }
  /** Do what the leader offered, or take back what it did. */
  const leadStep=(id:string,n:number,undo:boolean)=>perform(async()=>{
    if(!requireTrust())return
    try{await call({op:'leadStep',id,n,undo})}finally{await Promise.all([pullHistory(),pull()])}
  })
  async function copy(text:string){
    try{await navigator.clipboard.writeText(text);tell('Copied to clipboard.');return true}
    catch{report('Clipboard access unavailable. Select the text and copy it manually.');return false}
  }
  const reportedFactsBound=!!token&&confirmedToken===token&&readBinding!==null&&readBinding.token===token&&readBinding.pool===snapshot?.pool_sha256
  return {outside,cloudReports,lookOutside,carried,carry,session,loading,barred:barred?.of,forgetBarred:()=>setBarred(null),catalog,snapshot,history,page,panel,setPanel,theme,setTheme,textSize,setTextSize,notice,error,readError,readSlow,reportedFactsBound,now,
    ...computers,sheet,open,close,refreshing,working,pendingOp,leaders,
    /** Only its own factory shows it, also after the pool file of that one changed. */
    pending:pending?.file===session?.file?pending:null,sending,query,setQuery,results,navigate,
    /** When the last live check began. */
    checked:()=>lastLive.current,call,report,tell,pull,pullHistory,perform,signIn,signingIn,requireTrust,choose,openFactory,nameFactory,dismissFactory,allow,practice,create,settings,configureMaintenance,monitorUsage,preview,submit,control,turn,mayUse,leftovers,work,saveRouting,leadFirst,ask,leadStep,copy,...renewal}
}
export type App=ReturnType<typeof useSpool>
