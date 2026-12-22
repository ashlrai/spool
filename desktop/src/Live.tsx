import { useEffect, useMemo, useRef, useState } from 'react'
import { ArrowRight, ChartGantt, Check, CircleSlash, Coffee, Hand, MessageSquareText, Pause, Radio, Unplug, X } from 'lucide-react'
import { absolute, duration, runName, time, workerName } from './model'
import { openTrace } from './Trace'
import { Empty, IconButton, Spin, WorkerLabel, WorkerMark } from './ui'
import './live.css'
import type { App } from './useSpool'
import type { Activity, ActivityCall, ActivityRun, Awake } from './types'

const spans=[15,60,360,1440] as const
const spanName=(m:number)=>m<60?m+' min':m<1440?m/60+(m===60?' hour':' hours'):'1 day'
const ROW=24, PAD=10, MAX_ROWS=5

/** Follows the record while agents work, and only glances at it otherwise. */
function useActivity(app:App,minutes:number){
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
      if(alive)timer=setTimeout(get,busy?1500:8000)
    }
    void get()
    return()=>{alive=false;clearTimeout(timer)}
  },[call,minutes,busy])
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
type Lane={worker:string;items:Item[];rows:number;top:number;height:number}

function arrange(data:Activity,now:number,span:number):{lanes:Lane[];height:number}{
  const by=new Map<string,Item[]>()
  for(const run of data.runs)for(const c of run.calls)
    by.set(c.worker,[...by.get(c.worker)??[],{...c,run,kind:kind(run,c),row:0}])
  const latest=(items:Item[])=>Math.max(...items.map(i=>i.end??now+1))
  const lanes=[...by].map(([worker,items])=>{
    items.sort((a,b)=>a.start-b.start)
    // Calls that overlap get their own rows, whether an agent has several
    // slots or two short calls would be drawn on top of each other.
    const ends:number[]=[]
    for(const item of items){
      let row=ends.findIndex(end=>end<=item.start)
      if(row<0)row=ends.length<MAX_ROWS?ends.length:ends.indexOf(Math.min(...ends))
      ends[row]=item.end==null?Infinity:Math.max(item.end,item.start+span*.014);item.row=row
    }
    return {worker,items,rows:ends.length,top:0,height:ends.length*ROW+PAD*2}
  }).sort((a,b)=>latest(b.items)-latest(a.items)||a.worker.localeCompare(b.worker))
  let height=0
  for(const lane of lanes){lane.top=height;height+=lane.height}
  return {lanes,height}
}

const nameOf=(run:ActivityRun)=>runName(run.run)
function openJob(app:App,run:ActivityRun){
  if(run.job&&app.snapshot?.queue.jobs.some(j=>j.id===run.job)&&app.requireTrust())app.open({type:'job',id:run.job})
}
const clock=(seconds:number)=>{const n=Math.max(0,Math.floor(seconds));return Math.floor(n/60)+':'+String(n%60).padStart(2,'0')}
const took=(c:ActivityCall)=>c.elapsed_ms!=null&&c.elapsed_ms<60_000?(c.elapsed_ms/1000).toFixed(1)+'s':duration((c.end??c.start)-c.start)

function NowCards({app,data}:{app:App;data:Activity}){
  const open=data.runs.flatMap(run=>run.calls.filter(c=>c.outcome==='working').map(c=>({run,c})))
  if(!open.length)return null
  return <div className="nowCards" aria-label="Working now">{open.map(({run,c})=><article key={run.run+c.step+c.worker}>
    <WorkerMark id={c.worker} size={30}/>
    <div><b>{workerName(c.worker)}<time>{clock(app.now-c.start)}</time></b><p>{c.role==='reader'&&'Reviewing '}{nameOf(run)}{c.step>1&&', attempt '+c.step}</p></div>
    <IconButton text="Show its steps" icon={ChartGantt} run={()=>openTrace(app,run.run,c)}/>
    {run.job&&<button className="btn" onClick={()=>openJob(app,run)}><Hand size={14}/>Steer</button>}
  </article>)}</div>
}

/** The apps that agents use right now, and one button that ends it at once. */
function Hands({app,data}:{app:App;data:Activity}){
  const stopped=data.hands_stopped
  const used=new Set(data.runs.filter(r=>r.calls.some(c=>c.outcome==='working'&&c.start<=(r.hands?.at??0))).map(r=>r.hands!.app))
  if(!stopped&&!used.size)return null
  return <p className="handsNow">{stopped?'Agents can’t use apps, because you stopped it.':'Working in the background with '+[...used].join(', ')+'.'}
    <button className="btn" onClick={()=>void app.control(stopped?'handsResume':'handsStop')}>{stopped?'Allow apps again':'Stop using apps'}</button></p>
}

/** The Overview shows the same cards, but only while something is running. */
export function WorkingNow({app}:{app:App}){
  const {data}=useActivity(app,15)
  return data?<><Hands app={app} data={data}/><NowCards app={app} data={data}/></>:null
}

function Lanes({app,data,minutes}:{app:App;data:Activity;minutes:number}){
  const now=Math.max(app.now,data.as_of), start=now-minutes*60
  const {lanes,height}=useMemo(()=>arrange(data,now,minutes*60),[data,now,minutes])
  const [tip,setTip]=useState<{item:Item;x:number;y:number}>()
  const plot=useRef<HTMLDivElement>(null)
  const x=(at:number)=>Math.min(100,Math.max(0,(at-start)/(minutes*60)*100))
  const every=minutes*60/(minutes===15?5:minutes===60?6:minutes===360?6:8)
  const ticks:number[]=[]
  // Whole local clock times, in every timezone with a round offset.
  const zone=new Date().getTimezoneOffset()*60
  for(let t=Math.ceil((start-zone)/every)*every+zone;t<now;t+=every)ticks.push(t)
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
  return <div className="lanes">
    <div className="laneNames">{lanes.map(l=><div key={l.worker} style={{height:l.height}}><WorkerLabel id={l.worker}/></div>)}</div>
    <div className="lanePlot" ref={plot} style={{height}} onPointerLeave={()=>setTip(undefined)}>
      {ticks.filter(t=>x(t)>2).map(t=><i className="tick" key={t} style={{left:x(t)+'%'}}/>)}
      {lanes.map(l=><i className="rule" key={l.worker} style={{top:l.top+l.height}}/>)}
      <svg viewBox={'0 0 100 '+height} preserveAspectRatio="none" aria-hidden>{moves.map(m=>
        <path key={m.key} d={m.path} vectorEffect="non-scaling-stroke"/>)}</svg>
      {lanes.flatMap(l=>l.items.map(item=>{
        const from=x(item.start), to=item.end==null?100:x(item.end)
        return <button key={item.run.run+item.step+item.role} className={'call '+item.kind}
          style={{...(item.end==null?{right:0}:{left:'min('+from+'%, 100% - 6px)'}),width:'max(6px, calc('+(to-from)+'% - 2px))',top:l.top+PAD+item.row*ROW}}
          aria-label={workerName(item.worker)+', '+nameOf(item.run)+', '+kinds[item.kind].label}
          onPointerEnter={e=>hover(item,e.currentTarget)} onFocus={e=>hover(item,e.currentTarget)} onBlur={()=>setTip(undefined)}
          onClick={()=>openTrace(app,item.run.run,item)}><span>{item.notes>0&&<MessageSquareText size={11}/>}</span></button>
      }))}
      {tip&&<div className="callTip" role="tooltip" style={{left:tip.x,top:tip.y}}>
        <b>{tip.item.end==null?clock(now-tip.item.start):took(tip.item)}</b> {kinds[tip.item.kind].label}
        <span>{workerName(tip.item.worker)} {tip.item.role==='reader'?'reviewing':'writing'} {nameOf(tip.item.run)}, attempt {tip.item.step}</span>
        <span>{time(tip.item.start)}{tip.item.notes>0&&', with '+(tip.item.notes===1?'your note':tip.item.notes+' notes')}</span>
      </div>}
    </div>
    <div className="laneTimes">{ticks.filter(t=>x(t)>2&&x(t)<87).map(t=><time key={t} style={{left:x(t)+'%'}}>{time(t)}</time>)}<time className="nowTime">Now</time></div>
  </div>
}

function Legend({data}:{data:Activity}){
  const used=new Set(data.runs.flatMap(run=>run.calls.map(c=>kind(run,c))))
  return <div className="laneLegend">{(Object.keys(kinds) as Kind[]).filter(k=>used.has(k)).map(k=>{
    const Icon=kinds[k].icon;return <span key={k}><i className={'call '+k}/><Icon size={12}/>{kinds[k].label}</span>})}</div>
}

type Line={key:string;at:number;step:number;icon:typeof Check;tone:string;run:ActivityRun;call?:ActivityCall;text:React.ReactNode}
function story(data:Activity):Line[]{
  const lines:Line[]=[]
  for(const run of data.runs){
    const job=<b>{nameOf(run)}</b>
    for(const c of run.calls){
      const who=<WorkerLabel id={c.worker}/>, k=kind(run,c)
      const note=c.notes>0&&<em>with {c.notes===1?'your note':c.notes+' notes'}</em>
      lines.push({key:run.run+c.step+c.role+c.worker,at:c.end??c.start,step:c.step,run,call:c,icon:k==='passed'||k==='failed'?MessageSquareText:kinds[k].icon,
        tone:k==='working'?'blue':k==='lost'?'bad':'dim',
        text:c.outcome==='working'?<>{who} is {c.role==='reader'?'reviewing':'working on'} {job} {note}</>:
          c.outcome==='replied'?<>{who} {c.role==='reader'?'reviewed':'proposed a change to'} {job} in {took(c)} {note}</>:
          c.outcome==='quota'?<>{who} ran out of quota on {job}</>:c.outcome==='declined'?<>{who} declined {job}</>:
          c.outcome==='rejected'?<>{who} sent an answer for {job} that could not be used{c.why&&': '+c.why}</>:c.outcome==='stopped'?<>{who} ended without an answer on {job}{c.why&&': '+c.why}</>:<>Lost contact with {who} on {job}</>})
    }
    for(const m of run.marks)lines.push({key:run.run+m.kind+m.at+m.step,at:m.at,step:m.step,run,
      icon:m.kind==='passed'?Check:m.kind==='failed'?X:m.kind==='paused'?Pause:ArrowRight,tone:m.kind==='passed'?'good':m.kind==='failed'?'warn':'dim',
      text:m.kind==='passed'?<>{job} passed its checks</>:m.kind==='failed'?<>{job} failed its checks on attempt {m.step}</>:
        m.kind==='paused'?<>{job} paused</>:<>{job} moved from <WorkerLabel id={m.from}/> to <WorkerLabel id={m.worker}/></>})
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
  const [minutes,setMinutes]=useState<number>(60)
  const [more,setMore]=useState(false)
  const {data,failure}=useActivity(app,minutes)
  const lines=useMemo(()=>data?story(data):[],[data])
  const working=data?data.runs.reduce((n,r)=>n+r.calls.filter(c=>c.outcome==='working').length,0):0
  const calls=data?data.runs.reduce((n,r)=>n+r.calls.length,0):0
  return <div className="view liveView">
    <div className="intro"><div><h1>Live</h1><p role="status">{!data?'Reading recent work…':working?(working===1?'1 agent is':working+' agents are')+' working now':
      app.snapshot?.queue.consumer_active?'The queue is open. No agent has a call right now.':'Nothing is running.'}</p></div>
      <AwakeChip awake={app.snapshot?.queue.awake}/></div>
    {failure&&<div className="errorBox">{failure}</div>}
    {!data?!failure&&<Spin text="Reading recent work…"/>:<>
      <Hands app={app} data={data}/>
      <NowCards app={app} data={data}/>
      <section><div className="sectionHead"><h2>Agents</h2><span className="secondary">{calls===1?'1 call':calls+' calls'}</span><span className="push"/>
        <div className="segmented" aria-label="Time range">{spans.map(m=><button key={m} aria-pressed={minutes===m} onClick={()=>setMinutes(m)}>{spanName(m)}</button>)}</div></div>
        {calls?<div className="lanePanel"><Lanes app={app} data={data} minutes={minutes}/><Legend data={data}/></div>:
          <Empty icon={Radio} title={'No agent calls in the last '+spanName(minutes)} body="Run the queue and every call appears here as it happens. Open one to steer it."/>}
        {(data.truncated||data.unreadable>0)&&<p className="caption">{data.truncated&&'Only the most recent runs are shown. '}{data.unreadable>0&&data.unreadable+(data.unreadable===1?' run':' runs')+' could not be read.'}</p>}</section>
      {lines.length>0&&<section><div className="sectionHead"><h2>What happened</h2></div>
        <ol className="story">{lines.slice(0,more?200:14).map(l=>{const Icon=l.icon
          const row=<><i className={'storyIcon '+l.tone}><Icon size={13}/></i><span>{l.text}</span><time title={absolute(l.at)}>{time(l.at)}</time></>
          return <li key={l.key}>{l.call||l.run.job?<button onClick={()=>l.call?openTrace(app,l.run.run,l.call):openJob(app,l.run)}>{row}</button>:<div>{row}</div>}</li>})}</ol>
        {lines.length>14&&!more&&<button className="btn" onClick={()=>setMore(true)}>Show {Math.min(200,lines.length)-14} more</button>}</section>}
    </>}
  </div>
}
