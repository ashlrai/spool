import { useEffect, useMemo, useRef, useState, type KeyboardEvent } from 'react'
import { AppWindow, ArrowRight, Check, CircleSlash, Coffee, MessageSquarePlus, MessageSquareText, Pause, Radio, Unplug, X } from 'lucide-react'
import { absolute, duration, jobName, runJob, runName, time, usd, workerName } from './model'
import { useLasting } from './lasting'
import type { AtWork } from './inventory'
import { short, spent } from './Spend'
import { openTrace, traceSays } from './Trace'
import { AgentLabel, Empty, JobName, Spin, useWidth, WorkerLabel } from './ui'
import './live.css'
import { useSeconds, type App } from './useSpool'
import type { Activity, ActivityCall, ActivityRun, Awake } from './types'

const spans=[15,60,360,1440] as const
const spanName=(m:number)=>m<60?m+' min':m<1440?m/60+(m===60?' hour':' hours'):'1 day'
const inLast=(m:number)=>'the last '+spanName(m).replace(/^1 /,'')
const ROW=24, PAD=10, MAX_ROWS=5
const steps=[5,10,15,30,60,120,180,360]

/** Follows the record while agents work, and only glances at it otherwise. */
function useActivity(app:App,minutes:number,pace=1500){
  const [data,setData]=useState<Activity>()
  const [failure,setFailure]=useState('')
  const call=app.call, busy=!!app.snapshot?.queue.consumer_active||app.working
  useEffect(()=>{
    let alive=true
    let timer:ReturnType<typeof setTimeout>
    async function get(){
      if(!document.hidden)try{
        const next=await call<Activity>({op:'activity',minutes})
        if(!alive)return
        setData(next);setFailure('')
      }catch(e){if(alive)setFailure(String(e))}
      if(alive)timer=setTimeout(get,busy?pace:8000)
    }
    void get()
    return()=>{alive=false;clearTimeout(timer)}
  },[call,minutes,busy,pace])
  return {data,failure}
}

// The check that follows a writer's reply says how the work turned out.
type Kind='working'|'replied'|'passed'|'failed'|'stopped'|'lost'
const kinds:Record<Kind,{label:string;icon:typeof Check}>={
  working:{label:'Working now',icon:Radio},passed:{label:'Passed the checks',icon:Check},failed:{label:'Failed the checks',icon:X},
  replied:{label:'Replied',icon:MessageSquareText},stopped:{label:'Stopped without a change',icon:CircleSlash},lost:{label:'Lost contact',icon:Unplug},
}
function kind(run:ActivityRun,c:ActivityCall):Kind{
  if(c.outcome==='working'||c.outcome==='lost')return c.outcome
  if(c.outcome!=='replied')return 'stopped'
  const check=c.role==='writer'&&run.marks.find(m=>m.step===c.step&&(m.kind==='passed'||m.kind==='failed'))
  return check?check.kind as Kind:'replied'
}
type Item=ActivityCall&{run:ActivityRun;kind:Kind;row:number}
type Lane={worker:string;items:Item[];top:number;height:number}

const keyOf=({run,step,role,worker}:Item)=>run.run+step+role+worker
/** `least` is the time that a short call takes up on the screen. `kept` holds the
 * row of each call, as nothing should move when an older one leaves. */
function arrange(data:Activity,now:number,least:number,kept:Map<string,number>):{lanes:Lane[];height:number}{
  const idle=(l:Lane)=>Number(l.items.every(i=>(i.end??now)<now-600))
  const by=new Map<string,Item[]>()
  for(const run of data.runs)for(const c of run.calls)
    by.set(c.worker,[...by.get(c.worker)??[],{...c,run,kind:kind(run,c),row:0}])
  const lanes=[...by].map(([worker,items])=>{
    items.sort((a,b)=>a.start-b.start)
    // Calls that overlap get their own rows, whether an agent has several
    // slots or two short calls would be drawn on top of each other.
    const ends:number[]=[]
    for(const item of items){
      const key=keyOf(item),free=(row:number)=>!(ends[row]>item.start)
      let row=kept.get(key)??0
      if(!free(row)){
        for(row=0;!free(row);)row++
        // A call at work always has a row of its own, as its name stands there.
        const first=Math.min(...ends.slice(0,MAX_ROWS))
        if(row>=MAX_ROWS&&item.end!=null&&first<Infinity)row=ends.indexOf(first)
      }
      ends[row]=item.end==null?Infinity:Math.max(item.end,item.start+least)
      kept.set(key,item.row=row)
    }
    return {worker,items,top:0,height:ends.length*ROW+PAD*2}
    // By name, so a lane stays where it is. Only one that did nothing for ten minutes goes down.
  }).sort((a,b)=>idle(a)-idle(b)||workerName(a.worker).localeCompare(workerName(b.worker)))
  let height=0
  for(const lane of lanes){lane.top=height;height+=lane.height}
  return {lanes,height}
}

const nameOf=(run:ActivityRun)=>runName(run.run)
function openJob(app:App,run:Pick<ActivityRun,'job'>){
  if(run.job&&app.snapshot?.queue.jobs.some(j=>j.id===run.job)&&app.requireTrust())app.open({type:'job',id:run.job})
}
const clock=(seconds:number)=>{
  const n=Math.max(0,Math.floor(seconds)), two=(n:number)=>String(n).padStart(2,'0'), m=Math.floor(n/60)
  return (m<60?m:Math.floor(m/60)+':'+two(m%60))+':'+two(n%60)
}
/** What its tool told until now. */
const sum=(c?:Partial<ActivityCall>|null)=>c?.micro_usd?usd(c.micro_usd):c?.tokens?short(c.tokens)+' tokens':''
const took=(c:ActivityCall)=>c.elapsed_ms!=null&&c.elapsed_ms<60_000?(c.elapsed_ms/1000).toFixed(1)+'s':duration((c.end??c.start)-c.start)

/** What the agents of a job do. Between two calls its checks run. */
export const doing=(call?:Pick<ActivityCall,'role'>|null)=>!call?'checks':call.role==='reader'?'reviews':'writes'
/** An agent at work: on what and for how long. It opens the steps, and beside it is the way to steer.
 * Between two calls the checks of its job run. */
function NowCall({app,run,worker,call,since,took,children}:{app:App;run:Pick<ActivityRun,'run'|'job'>;worker:string;call?:Pick<ActivityCall,'role'|'step'>&Partial<ActivityCall>;since:number;took:string;children?:React.ReactNode}){
  const id=runJob(run.run), name=jobName(id), attempt=call&&call.step>1?', attempt '+call.step:''
  const does=[children||call?.role!=='writer'?doing(call):'',sum(call)].filter(Boolean).join(', ')
  return <><button className="nowCall" title={id+attempt} aria-label={[workerName(worker),name+attempt,does,took].filter(Boolean).join(', ')+'. '+traceSays(app,run.run)}
      onClick={()=>openTrace(app,run.run,call&&{worker,step:call.step,start:since})}>
      {children}<span className="nowJob"><JobName id={id}/>{does&&<small>{does}</small>}</span><time>{took}</time></button>
    {run.job&&<button className="iconButton" title="Steer with a note" aria-label={'Steer '+name} onClick={()=>{
      openJob(app,run);requestAnimationFrame(()=>document.querySelector<HTMLElement>('.noteBar textarea')?.focus())}}><MessageSquarePlus size={15}/></button>}</>
}

/** The apps that agents use right now, and one button that ends it at once. */
function Hands({app,data}:{app:App;data:Activity}){
  const stopped=data.hands_stopped
  const used=new Set(data.runs.filter(r=>r.calls.some(c=>c.outcome==='working'&&c.start<=(r.hands?.at??0))).map(r=>r.hands!.app))
  if(!stopped&&!used.size)return null
  return <p className="markLine"><AppWindow size={16}/><span>{stopped?'Agents can’t use apps, because you stopped it.':'Working in the background with '+new Intl.ListFormat('en').format(used)+'.'}</span>
    <span className="push"/><button className="btn" onClick={()=>void app.control(stopped?'handsResume':'handsStop')}>{stopped?'Allow apps again':'Stop using apps'}</button></p>
}

const FEW=6
/** Home shows who works now, the longest first. The rest is on Live, where the seconds run. */
export function WorkingNow({app,all}:{app:App;all:AtWork}){
  // The jobs say who works. Only what agents do in apps needs the record, and it is dear to read.
  const {data}=useActivity(app,1,15_000)
  // So that what is below does not jump, whoever is done leaves an empty place for two minutes.
  const used=useRef<number[]>([]).current, open=all.slice(0,FEW)
  open.forEach((_,i)=>{used[i]=app.now})
  const places=used.filter(at=>at>app.now-120).length
  return <section aria-label="Working now"><div className="sectionHead"><h2>Working now</h2>{all.length>FEW&&<span className="secondary">{FEW} of {all.length}</span>}<span className="push"/>
      <button className="link" aria-label="View all in Live" onClick={()=>app.navigate('live')}>View all</button></div>
      <ul className="nowList">{open.map(({key,row,job,since})=><li key={key}><NowCall app={app} run={{run:job.run,job:job.away?null:job.id}} worker={row.worker!} call={job.calling} since={since} took={duration(app.now-since)}><AgentLabel id={row.worker!}/></NowCall></li>)}
        {Array.from({length:Math.max(0,places-open.length)},(_,i)=><li key={i} aria-hidden/>)}</ul>
      {!places&&<p className="caption">No agent has a call right now.</p>}
      {data&&<Hands app={app} data={data}/>}</section>
}

function Lanes({app,data,minutes}:{app:App;data:Activity;minutes:number}){
  const now=Math.max(useSeconds(),data.as_of), start=now-minutes*60
  const [plot,width]=useWidth<HTMLDivElement>(600,20)
  const kept=useRef(new Map<string,number>()).current
  const {lanes,height}=useMemo(()=>arrange(data,now,minutes*480/width,kept),[data,now,minutes,width,kept])
  const [tip,setTip]=useState<{item:Item;x:number;y:number}>()
  const [stop,setStop]=useState('')
  const x=(at:number)=>Math.min(100,Math.max(0,(at-start)/(minutes*60)*100))
  const every=60*(steps.find(m=>m/minutes*width>=64)??minutes)
  const ticks:number[]=[]
  // Whole local clock times, in every timezone with a round offset, that have room for
  // half a label on the left and keep clear of Now.
  const zone=new Date().getTimezoneOffset()*60
  for(let t=Math.ceil((start-zone)/every)*every+zone;t<now;t+=every)if(x(t)*width>2600&&x(t)*width<(width-64)*100)ticks.push(t)
  const hover=(item:Item,el:HTMLElement)=>{
    const box=plot.current!.getBoundingClientRect(), mark=el.getBoundingClientRect()
    setTip({item,x:Math.min(box.width-120,Math.max(120,mark.left+mark.width/2-box.left)),y:mark.top-box.top})
  }
  // A line joins the two calls when a run moves to another writer.
  const bars=lanes.flatMap(l=>l.items.map(item=>({item,top:l.top+PAD+item.row*ROW+2})))
  const moves=data.runs.flatMap(run=>{
    const calls=bars.filter(b=>b.item.run===run&&b.item.role==='writer').sort((a,b)=>a.item.start-b.item.start)
    return calls.slice(1).flatMap((b,i)=>{
      const a=calls[i]
      return a.item.worker===b.item.worker?[]:[{key:run.run+b.item.start,path:'M'+x(a.item.end??now)+' '+(a.top+10)+'H'+x(b.item.start)+'V'+(b.top+(a.top<b.top?0:20))}]
    })
  })
  // One stop for the Tab key, however many calls there are. The arrow keys move in it.
  const at=Math.max(0,bars.findIndex(b=>keyOf(b.item)===stop))
  function keys(e:KeyboardEvent){
    const here=bars[at].item, lane=lanes.findIndex(l=>l.items.includes(here)), items=lanes[lane].items, i=items.indexOf(here)
    const near=(l?:Lane)=>l&&[...l.items].sort((a,b)=>Math.abs(a.start-here.start)-Math.abs(b.start-here.start))[0]
    const next=({ArrowLeft:items[i-1],ArrowRight:items[i+1],ArrowUp:near(lanes[lane-1]),ArrowDown:near(lanes[lane+1]),Home:items[0],End:items.at(-1)} as Record<string,Item|undefined>)[e.key]
    if(!next)return
    e.preventDefault()
    plot.current!.querySelectorAll<HTMLElement>('.call')[bars.findIndex(b=>b.item===next)].focus()
  }
  const open=bars.filter(b=>b.item.end==null)
  return <div className={'lanes'+(open.length||app.snapshot?.queue.consumer_active?' withNow':'')}>
    <div className="laneHead"><div className="laneTimes">{ticks.map(t=><time key={t} style={{left:x(t)+'%'}}>{time(t)}</time>)}<time className="nowTime">Now</time></div></div>
    <div className="laneBody">{lanes.slice(1).map(l=><i className="rule" key={l.worker} style={{top:l.top}}/>)}
    <div className="laneNames">{lanes.map(l=><div key={l.worker} style={{height:l.height}} title={workerName(l.worker)}><WorkerLabel id={l.worker}/></div>)}</div>
    <div className="lanePlot" ref={plot} style={{height}} role="group" aria-label={'Calls of '+inLast(minutes)+'. The arrow keys move between them.'} onKeyDown={keys} onPointerLeave={()=>setTip(undefined)}>
      {ticks.map(t=><i className="tick" key={t} style={{left:x(t)+'%'}}/>)}
      <svg viewBox={'0 0 100 '+height} preserveAspectRatio="none" aria-hidden>{moves.map(m=>
        <path key={m.key} d={m.path} vectorEffect="non-scaling-stroke"/>)}</svg>
      {bars.map(({item,top},i)=>{
        const from=x(item.start), to=item.end==null?100:x(item.end), key=keyOf(item)
        return <button key={key} className={'call '+item.kind} tabIndex={i===at?0:-1}
          style={{...(item.end==null?{right:0}:{left:'min('+from+'%, 100% - 6px)'}),width:'max(6px, calc('+(to-from)+'% - 2px))',top:top-2}}
          aria-label={workerName(item.worker)+', '+nameOf(item.run)+', '+kinds[item.kind].label}
          onPointerEnter={e=>hover(item,e.currentTarget)} onFocus={e=>{setStop(key);hover(item,e.currentTarget)}} onBlur={()=>setTip(undefined)}
          onClick={()=>openTrace(app,item.run.run,item)}><span>{item.notes>0&&<MessageSquareText size={11}/>}</span></button>
      })}
      {tip&&<div className="callTip" role="tooltip" style={{left:tip.x,top:tip.y}}>
        <b>{tip.item.end==null?clock(now-tip.item.start):took(tip.item)}</b> {kinds[tip.item.kind].label}
        <span>{workerName(tip.item.worker)} {tip.item.role==='reader'?'reviewing':'writing'} {nameOf(tip.item.run)}, attempt {tip.item.step}</span>
        <span>{time(tip.item.start)}{tip.item.notes>0&&', with '+(tip.item.notes===1?'your note':tip.item.notes+' notes')}</span>
        {spent([tip.item])&&<span>{spent([tip.item])}</span>}
      </div>}
    </div>
    <ul className="laneNow" aria-label="Working now">{open.map(({item,top})=><li key={keyOf(item)} style={{top}}><NowCall app={app} run={item.run} worker={item.worker} call={item} since={item.start} took={clock(now-item.start)}/></li>)}</ul></div>
  </div>
}

function Legend({data}:{data:Activity}){
  const used=new Set(data.runs.flatMap(run=>run.calls.map(c=>kind(run,c))))
  return <div className="laneLegend">{(Object.keys(kinds) as Kind[]).filter(k=>used.has(k)).map(k=>{
    const Icon=kinds[k].icon;return <span key={k}><i className={'call '+k}/><Icon size={12}/>{kinds[k].label}</span>})}</div>
}

type Line={key:string;at:number;step:number;icon:typeof Check;tone:string;run:ActivityRun;call?:ActivityCall;by?:ActivityCall;text:React.ReactNode}
const noteOf=(c:ActivityCall)=>c.notes>0&&<em>with {c.notes===1?'your note':c.notes+' notes'}</em>
function story(data:Activity):Line[]{
  const lines:Line[]=[]
  for(const run of data.runs){
    const job=<b><JobName id={runJob(run.run)}/></b>
    for(const c of run.calls){
      const who=<WorkerLabel id={c.worker}/>, k=kind(run,c)
      // The timeline names who works, and a check says who wrote what it judged.
      if(k==='working'||k==='passed'||k==='failed')continue
      const note=noteOf(c)
      lines.push({key:run.run+c.step+c.role+c.worker,at:c.end??c.start,step:c.step,run,call:c,icon:kinds[k].icon,
        tone:k==='lost'?'bad':'dim',
        text:c.outcome==='replied'?<>{who} {c.role==='reader'?'reviewed':'proposed a change to'} {job} in {took(c)} {note}</>:
          c.outcome==='quota'?<>{who} ran out of quota on {job}</>:c.outcome==='declined'?<>{who} declined {job}</>:
          c.outcome==='rejected'?<>{who} sent an answer for {job} that could not be used{c.why&&': '+c.why}</>:c.outcome==='stopped'?<>{who} ended without an answer on {job}{c.why&&': '+c.why}</>:<>Lost contact with {who} on {job}</>})
    }
    for(const m of run.marks){
      const by=m.kind==='passed'||m.kind==='failed'?run.calls.find(c=>c.step===m.step&&kind(run,c)===m.kind):undefined
      lines.push({key:run.run+m.kind+m.at+m.step,at:m.at,step:m.step,run,by,call:by,
      icon:m.kind==='passed'?Check:m.kind==='failed'?X:m.kind==='paused'?Pause:ArrowRight,tone:m.kind==='passed'?'good':m.kind==='failed'?'warn':'dim',
      text:m.kind==='passed'?<>{job} passed its checks {by&&noteOf(by)}</>:m.kind==='failed'?<>{job} failed its checks on attempt {m.step} {by&&noteOf(by)}</>:
        m.kind==='paused'?<>{job} paused</>:<>{job} moved from <WorkerLabel id={m.from}/> to <WorkerLabel id={m.worker}/></>})
    }
  }
  // Quick attempts end in the same second. The later one goes on top, and a
  // check above the reply it judges.
  const last=(l:Line)=>l.icon===Check||l.icon===X?1:0
  return lines.sort((a,b)=>b.at-a.at||(a.run===b.run?b.step-a.step:0)||last(b)-last(a))
}

const awakeText:Record<string,string>={held:'Awake',starting:'Connecting',unsupported:'Can’t be kept awake',refused:'Refused by the system',unreachable:'Unreachable, retrying',allowed:'Allowed to sleep'}
function AwakeChip({awake}:{awake?:Awake}){
  if(!awake)return null
  const all=[['This computer',awake.here],...Object.entries(awake.hosts)] as [string,string][]
  const held=all.filter(([,state])=>state==='held').length
  if(!held&&awake.here==='allowed')return null
  const trouble=all.filter(([,state])=>!['held','starting','allowed'].includes(state)).length
  return <details className="awake"><summary className={trouble?'warnText':''}><Coffee size={14}/>{held===1?'Keeping 1 computer awake':'Keeping '+held+' computers awake'}{trouble>0&&', '+trouble+' may sleep'}</summary>
    <ul>{all.map(([name,state])=><li key={name}><span>{name}</span><span className={state==='held'?'good':['starting','allowed'].includes(state)?'secondary':'warnText'}>{awakeText[state]??state}</span></li>)}</ul></details>
}

export function Live({app}:{app:App}){
  const [minutes,setMinutes]=useLasting<number>('live.minutes',60)
  const [more,setMore]=useLasting('live.more',false)
  const {data,failure}=useActivity(app,minutes)
  const lines=useMemo(()=>data?story(data):[],[data])
  const working=data?data.runs.reduce((n,r)=>n+r.calls.filter(c=>c.outcome==='working').length,0):0
  const all=data?data.runs.flatMap(r=>r.calls):[], calls=all.length, cost=spent(all)
  return <div className="view liveView">
    <div className="intro"><div><h1>Live</h1><p role="status">{!data?failure?'No reading yet.':'Reading recent work…':working?(working===1?'1 agent is':working+' agents are')+' working now':
      app.snapshot?.queue.consumer_active?'The queue is open. No agent has a call right now.':'Nothing is running.'}</p></div>
      <AwakeChip awake={app.snapshot?.queue.awake}/></div>
    {failure&&<div className="errorBox" role="alert">{failure} Spool keeps trying.{data&&' Below is the last reading.'}</div>}
    {!data?!failure&&<Spin text="Reading recent work…"/>:<>
      <Hands app={app} data={data}/>
      <section><div className="sectionHead"><h2>Agents</h2><span className="secondary">{calls===1?'1 call':calls+' calls'}{cost&&', '+cost}</span><span className="push"/>
        <div className="segmented" role="group" aria-label="Time range">{spans.map(m=><button key={m} aria-pressed={minutes===m} onClick={()=>setMinutes(m)}>{spanName(m)}</button>)}</div></div>
        {calls?<div className="lanePanel"><Lanes key={minutes} app={app} data={data} minutes={minutes}/><Legend data={data}/></div>:
          <Empty icon={Radio} title={'No agent calls in '+inLast(minutes)} body="Run the queue and every call appears here as it happens. Open one to steer it."/>}
        {(calls>0&&data.truncated||data.unreadable>0)&&<p className="caption">{calls>0&&data.truncated&&'Only the most recent runs are shown. '}{data.unreadable>0&&data.unreadable+(data.unreadable===1?' run':' runs')+' could not be read.'}</p>}</section>
      {lines.length>0&&<section><div className="sectionHead"><h2>What happened</h2></div>
        <ol className="story">{lines.slice(0,more?200:14).map(l=>{const Icon=l.icon
          const row=<><i className={'storyIcon '+l.tone}><Icon size={13}/></i><span>{l.text}</span>{l.by&&<small><WorkerLabel id={l.by.worker}/>{took(l.by)}</small>}<time title={absolute(l.at)}>{time(l.at)}</time></>
          return <li key={l.key}>{l.call||l.run.job?<button onClick={()=>l.call?openTrace(app,l.run.run,l.call):openJob(app,l.run)}>{row}</button>:<div>{row}</div>}</li>})}</ol>
        {lines.length>14&&!more&&<button className="btn" onClick={()=>setMore(true)}>Show {Math.min(200,lines.length)-14} more</button>}</section>}
    </>}
  </div>
}
