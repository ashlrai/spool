import { useEffect, useMemo, useRef, useState, type KeyboardEvent } from 'react'
import { AppWindow, ArrowRight, Check, CircleSlash, Coffee, MessageSquarePlus, MessageSquareText, Pause, Radio, Unplug, X } from 'lucide-react'
import { absolute, blockedBy, count, duration, elsewhere, failing, jobName, jobsOf, jobTitle, ownName, runJob, runName, running, shared, staleQueue, time, usd, waits, workerName, workName, workOf } from './model'
import { useLasting } from './lasting'
import { Slide } from './motion'
import type { AtWork } from './inventory'
import { short, spent } from './Spend'
import { openTrace, traceSays } from './Trace'
import { tell as explain } from './Tip'
import { AgentLabel, Empty, JobName, useWidth, WorkerLabel, WorkerMark } from './ui'
import './live.css'
import { CheckRail } from './SpoolGraph'
import { outsideKey, outsideWorkLabel, outsideWorking } from './Outside'
import { Brand, brandKey } from './brands'
import { mateActive, mateWork } from './accounts'
import { cloudReportLabel, reportedCloudWorking } from './reportedCloud'
import { useSeconds, type App } from './useSpool'
import type { Account, Activity, ActivityCall, ActivityRun, Awake, Outside, ReportedCloud, Snapshot, Work, Worker } from './types'

const spans=[15,60,360,1440] as const
const spanName=(m:number)=>m<60?m+' min':m<1440?m/60+(m===60?' hour':' hours'):'1 day'
const inLast=(m:number)=>'the last '+spanName(m).replace(/^1 /,'')
const ROW=28, PAD=8, MAX_ROWS=5
const steps=[5,10,15,30,60,120,180,360]

/** Follows the record while agents work, and only glances at it otherwise. */
function useActivity(app:App,minutes:number,pace=1500){
  const [data,setData]=useState<Activity>()
  const [failure,setFailure]=useState('')
  const call=app.call, busy=!!app.snapshot?.queue.consumer_active||app.working
  const delay=busy?pace:8000
  const poll=useRef<{delay:number;wake?:()=>void}>({delay}).current
  // A change of pace can interrupt the wait between reads. Let a read in progress finish.
  useEffect(()=>{poll.delay=delay;poll.wake?.()},[delay,poll])
  useEffect(()=>{
    let alive=true
    let timer:ReturnType<typeof setTimeout>
    async function get(){
      poll.wake=undefined
      if(!document.hidden)try{
        const next=await call<Activity>({op:'activity',minutes})
        if(!alive)return
        setData(next);setFailure('')
      }catch(e){if(alive)setFailure(String(e))}
      if(alive){
        timer=setTimeout(get,poll.delay)
        poll.wake=()=>{clearTimeout(timer);void get()}
      }
    }
    void get()
    return()=>{alive=false;clearTimeout(timer);poll.wake=undefined}
  },[call,minutes,poll])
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
type Item=ActivityCall&{run:ActivityRun;kind:Kind;row:number;received?:string;sent?:string}
type Handoff={from:Item;to:Item;at:number}
type Lane={worker:string;items:Item[];top:number;height:number}

const keyOf=({run,step,role,worker,start}:Item)=>JSON.stringify([run.run,step,role,worker,start])
/** `least` is the time that a short call takes up on the screen. `kept` holds the
 * row of each call, as nothing should move when an older one leaves. */
function arrange(data:Activity,now:number,start:number,least:number,kept:Map<string,number>){
  const idle=(l:Lane)=>Number(l.items.every(i=>(i.end??now)<now-600))
  const by=new Map<string,Item[]>()
  const moves:Handoff[]=[],since=Math.max(start,data.since)
  for(const run of data.runs){
    const marks=run.marks.filter(m=>m.kind==='handoff')
    let previous:Item|undefined
    for(const c of run.calls){
      // A finished call outside the current window has no visible interval.
      // An omitted writer still breaks dispatch adjacency for handoffs.
      if(c.end!=null&&c.end<start){if(c.role==='writer')previous=undefined;continue}
      const item:Item={...c,run,kind:kind(run,c),row:0},items=by.get(c.worker)??[]
      items.push(item);by.set(c.worker,items)
      if(c.role!=='writer')continue
      // In dispatch order. A return to the original writer has no handoff.
      // A mark can name an earlier owner, so never infer a link from proximity.
      const from=previous,end=from?.end
      previous=item
      if(!from?.worker||!c.worker||from.worker===c.worker||end==null||from.outcome==='lost'||from.outcome==='working')continue
      if(!(from.start>0&&from.start<=end&&end>=since&&c.start<=data.as_of&&from.step>0&&from.step<=c.step))continue
      const i=marks.findIndex(m=>m.from===from.worker&&m.worker===c.worker&&m.step===c.step&&m.at>=end&&m.at<=c.start)
      if(i<0)continue
      const [{at}]=marks.splice(i,1)
      from.sent='Handed to '+workName(c.worker,c)+' at '+time(at)
      item.received='Took over from '+workName(from.worker,from)+' at '+time(at)
      moves.push({from,to:item,at})
    }
  }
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
  const bars=lanes.flatMap(l=>l.items.map(item=>({item,top:l.top+PAD+item.row*ROW})))
  const middle=new Map(bars.map(({item,top})=>[item,top+ROW/2]))
  return {lanes,height,moves,bars,middle,used:new Set(bars.map(b=>b.item.kind))}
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
function NowCall({app,run,worker,work,call,since,took,children,hosted=false}:{app:App;run:Pick<ActivityRun,'run'|'job'>;worker:string;work:Work;call?:Pick<ActivityCall,'role'|'step'>&Partial<Pick<ActivityCall,'micro_usd'|'tokens'>>;since:number;took:string;children?:React.ReactNode;hosted?:boolean}){
  const id=runJob(run.run), name=jobName(id), attempt=call&&call.step>1?', attempt '+call.step:''
  const does=[hosted?'hosted session':'',children||call?.role!=='writer'?doing(call):'',sum(call)].filter(Boolean).join(', ')
  return <><button className="nowCall" title={id+attempt} aria-label={[workName(worker,work),name+attempt,does,took].filter(Boolean).join(', ')+'. '+traceSays(app,run.run)}
      onClick={()=>openTrace(app,run.run,call&&{worker,step:call.step,start:since})}>
      {children}<span className="nowJob"><JobName id={id}/>{does&&<small>{does}</small>}</span><time>{took}</time></button>
    {run.job&&<button className="iconButton" title="Steer with a note" aria-label={'Steer '+name} onClick={()=>{
      openJob(app,run);requestAnimationFrame(()=>document.querySelector<HTMLElement>('.noteBar textarea')?.focus())}}><MessageSquarePlus size={16}/></button>}</>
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
/** These are reported persistent-agent signs, not active Spool calls. */
export function PersistentEvidence({app,mates}:{app:App;mates:Account[]}){
  if(!mates.length)return null
  return <section aria-label="Persistent agent evidence"><div className="sectionHead"><h3>Persistent agent evidence</h3></div>
    <p className="caption">Open pull requests and reported signs of work. Live session, model and entitlement are unconfirmed.</p>
    <ul className="nowList nowReports">{mates.map(a=>{
      const mate=a.teammate!,seen=mate.seen_at
      const known=typeof seen==='number'&&Number.isFinite(seen)&&seen>0&&seen<=app.now
      const stale=!known||app.now-seen!>=86400||!!mate.failed||a.fix==='refresh'||!mate.open.length
      return <li key={a.id}><Brand id={a.mark??'unknown'} size={16}/> <b>{a.name}</b> — {known?'Last seen '+duration(app.now-seen!)+' ago':'Last observation unavailable'}.
        {stale?' Current status not confirmed.':' Recent reported work.'}</li>
    })}</ul></section>
}
/** Same snapshot and order as the rows, including those behind Show all. */
function ActivityStrip({all,local,outside,cloudReports}:{all:AtWork;local:Account[];outside:Outside[];cloudReports:ReportedCloud[]}){
  // Leave the detail list in reach even for a large queue.
  const limit=24,first=all.slice(0,limit),shown=new Set(first.map(({row})=>row.tool)),also:string[]=[]
  for(let i=limit;i<all.length&&also.length<3;i++){
    const {tool}=all[i].row
    if(tool&&!shown.has(tool)){shown.add(tool);also.push(tool)}
  }
  const caption=(total:number,one:string,many?:string,more?:string[])=><figcaption>{count(total,one,many)}{total>limit&&' (first '+limit+' shown)'}
    {!!more?.length&&'. Also '+new Intl.ListFormat('en').format(more)+'.'}</figcaption>
  const square=(key:string,mark:string,label:string)=><span key={key} role="img" data-thread={brandKey(mark)??''} title={label} aria-label={label}><Brand id={mark} size={12}/></span>
  const reports=[
    ...local.map(a=>square('mate:'+a.id,a.mark??'local',a.name+', owner-local activity report (provider session unverified)')),
    ...outside.map(a=>square('outside:'+outsideKey(a),a.mark,outsideWorkLabel(a))),
    ...cloudReports.map(a=>square('cloud-report:'+a.id,a.mark,cloudReportLabel(a))),
  ]
  if(!all.length&&!reports.length)return null
  return <div className="activityStrip" role="group" aria-label="Current activity">
    {!!all.length&&<figure><span>{first.map(({key,row,job})=>{
      const id=row.worker!,who=[...new Set([row.tool,row.account,workName(id,workOf(job,id))].filter(Boolean))]
      const what=job.away?'hosted session for':doing(job.calling)
      return square(key,row.mark,[...who,what+' '+jobTitle(runJob(job.run))].join(', '))
    })}</span>{caption(all.length,'observed work entry','observed work entries',also)}</figure>}
    {!!reports.length&&<figure className="unverified"><span>{reports.slice(0,limit)}</span>
      {caption(reports.length,'unverified report')}</figure>}
  </div>
}

/** Home shows the longest work entries first, with an inline option to show all. */
export function WorkingNow({app,all,local=[],outside=[],cloudReports=[]}:{app:App;all:AtWork;local?:Account[];outside?:Outside[];cloudReports?:ReportedCloud[]}){
  // The jobs say who works. Only what agents do in apps needs the record, and it is dear to read.
  const {data}=useActivity(app,1,15_000)
  const [expanded,setExpanded]=useLasting('home.workingNowExpanded',false)
  const viewAll=useRef<HTMLButtonElement>(null)
  // A collapsing list must release the extra reserved places immediately.
  const used=useRef<number[]>([]).current, open=expanded?all:all.slice(0,FEW)
  if(!expanded)used.length=Math.min(used.length,FEW)
  open.forEach((_,i)=>{used[i]=app.now})
  const places=used.filter(at=>at>app.now-120).length
  return <section aria-label="Working now"><div className="sectionHead"><h2>Working now</h2>{!expanded&&all.length>FEW&&<span className="secondary">{FEW} of {all.length}</span>}<span className="push"/>
      <button ref={viewAll} className="link" aria-label="View all in Live" onClick={()=>app.navigate('live')}>View all</button></div>
      <ActivityStrip all={all} local={local} outside={outside} cloudReports={cloudReports}/>
      <Slide as="ul" className="nowList">{open.map(({key,row,job,since})=>{const id=row.worker!,work=workOf(job,id)
        return <li key={key}><NowCall app={app} run={{run:job.run,job:job.away?null:job.id}} worker={id} work={work} hosted={!!job.away} call={job.calling} since={since} took={duration(app.now-since)}><AgentLabel id={id} work={work}/></NowCall></li>})}
        {Array.from({length:Math.max(0,places-open.length)},(_,i)=><li key={i} aria-hidden/>)}</Slide>
      {!places&&<p className="caption">No work entries observed in this snapshot.</p>}
      {(all.length>FEW||expanded)&&<button className="btn" aria-expanded={expanded} onClick={()=>{if(expanded&&all.length<=FEW)viewAll.current?.focus();setExpanded(!expanded)}}>{expanded?'Show fewer work entries':'Show all '+all.length+' work entries'}</button>}
      <ActivityReports app={app} local={local} outside={outside} cloudReports={cloudReports}/>
      {data&&<Hands app={app} data={data}/>}</section>
}

/** Activity outside Spool is never a queue call or a provider-confirmed session. */
function ActivityReports({app,local=[],outside=[],cloudReports=[]}:{app:App;local?:Account[];outside?:Outside[];cloudReports?:ReportedCloud[]}){
  return (local.length||outside.length||cloudReports.length)?<><p className="caption">Separate activity reports, not observed jobs</p><ul className="nowList nowReports">{local.map(a=><li key={'mate:'+a.id}><button className="link" onClick={()=>app.navigate('usage')}><Brand id={a.mark??'local'} size={16}/> {a.name}</button> — {mateWork(a,app.now)}</li>)}{outside.map(a=><li key={'outside:'+outsideKey(a)}><button className="link" onClick={()=>app.navigate('usage')}><Brand id={a.mark} size={16}/> {outsideWorkLabel(a)}</button></li>)}{cloudReports.map(a=><li key={'cloud-report:'+a.id}><Brand id={a.mark} size={16}/> {cloudReportLabel(a)}</li>)}</ul></>:null
}

/** An agent can go from one model to another. Then its lane has what their names have in common, or else its
 * own name, and each call says its model. */
function LaneName({lane:{worker,items,height}}:{lane:Lane}){
  const models=[...new Set(items.map(i=>workName(worker,i)))],name=shared(models)||ownName(worker)
  return <div style={{height}} title={[...new Set([name,...models])].join('\n')}>
    <span className="inlineName"><WorkerMark id={worker} of="model" size={20} work={models.length>1?{uses:name}:items[0]}/><span>{name}</span></span></div>
}

function Lanes({app,data,minutes}:{app:App;data:Activity;minutes:number}){
  const now=Math.max(useSeconds(),data.as_of), start=now-minutes*60
  const [plot,width]=useWidth<HTMLDivElement>(600,20)
  const kept=useRef(new Map<string,number>()).current
  const {lanes,height,moves,bars,middle,used}=useMemo(()=>arrange(data,now,start,minutes*480/width,kept),[data,now,start,minutes,width,kept])
  const [hover,setHover]=useState('')
  const [stop,setStop]=useState('')
  const x=(at:number)=>Math.min(100,Math.max(0,(at-start)/(minutes*60)*100))
  const every=60*(steps.find(m=>m/minutes*width>=64)??minutes)
  const ticks:number[]=[]
  // Whole local clock times, in every timezone with a round offset, that have room for
  // half a label on the left and keep clear of Now.
  const zone=new Date().getTimezoneOffset()*60
  for(let t=Math.ceil((start-zone)/every)*every+zone;t<now;t+=every)if(x(t)*width>2600&&x(t)*width<(width-64)*100)ticks.push(t)
  // One stop for the Tab key, however many calls there are. The arrow keys move in it.
  const at=Math.max(0,bars.findIndex(b=>keyOf(b.item)===stop))
  function keys(e:KeyboardEvent){
    const here=bars[at].item, lane=lanes.findIndex(l=>l.items.includes(here)), items=lanes[lane].items, i=items.indexOf(here)
    const near=(l?:Lane)=>l&&[...l.items].sort((a,b)=>Math.abs(a.start-here.start)-Math.abs(b.start-here.start))[0]
    const next=({ArrowLeft:items[i-1],ArrowRight:items[i+1],ArrowUp:near(lanes[lane-1]),ArrowDown:near(lanes[lane+1]),Home:items[0],End:items.at(-1)} as Record<string,Item|undefined>)[e.key]
    if(!next)return
    e.preventDefault()
    const target=plot.current!.querySelectorAll<HTMLElement>('.call')[bars.findIndex(b=>b.item===next)]
    target.focus()
    explain(target)
  }
  const open=bars.filter(b=>b.item.end==null)
  return <><div className={'lanes'+(open.length||app.snapshot?.queue.consumer_active?' withNow':'')}>
    <div className="laneHead"><div className="laneTimes">{ticks.map(t=><time key={t} style={{left:x(t)+'%'}}>{time(t)}</time>)}<time className="nowTime">Now</time></div></div>
    <div className="laneBody">{lanes.slice(1).map(l=><i className="rule" key={l.worker} style={{top:l.top}}/>)}
    <div className="laneNames">{lanes.map(l=><LaneName key={l.worker} lane={l}/>)}</div>
    <div className="lanePlot" ref={plot} style={{height}} role="group" aria-label={'Calls of '+inLast(minutes)+'. The arrow keys move between them.'} onKeyDown={keys}>
      {ticks.map(t=><i className="tick" key={t} style={{left:x(t)+'%'}}/>)}
      <svg viewBox={'0 0 100 '+height} preserveAspectRatio="none" aria-hidden>{moves.map(({from,to,at})=>{
        const a=middle.get(from),b=middle.get(to),turn=x(at),first=keyOf(from),last=keyOf(to)
        const state=hover===first||hover===last?' pointed':stop===first||stop===last?' selected':''
        return <path key={last} className={'handoff'+state} vectorEffect="non-scaling-stroke"
          d={'M'+x(from.end!)+' '+a+'C'+turn+' '+a+' '+turn+' '+b+' '+x(to.start)+' '+b}/>
      })}</svg>
      {bars.map(({item,top},i)=>{
        const from=x(item.start), to=item.end==null?100:x(item.end), key=keyOf(item)
        return <button key={key} className={'call '+item.kind} tabIndex={i===at?0:-1}
          style={{...(item.end==null?{right:0}:{left:'min('+from+'%, 100% - 6px)'}),width:'max(6px, calc('+(to-from)+'% - 2px))',top}}
          aria-label={workName(item.worker,item)+', '+nameOf(item.run)+', '+kinds[item.kind].label}
          title={[(item.end==null?clock(now-item.start):took(item))+' '+kinds[item.kind].label,
            workName(item.worker,item)+(item.role==='reader'?' reviewing ':' writing ')+nameOf(item.run)+', attempt '+item.step,
            time(item.start)+(item.notes>0?', with '+(item.notes===1?'your note':item.notes+' notes'):''),spent([item]),item.received,item.sent].filter(Boolean).join('\n')}
          onFocus={()=>setStop(key)}
          onMouseEnter={()=>{if(item.sent||item.received)setHover(key)}} onMouseLeave={()=>setHover('')}
          onClick={()=>openTrace(app,item.run.run,item)}><span>{item.notes>0&&<MessageSquareText size={12}/>}</span></button>
      })}
    </div>
    <ul className="laneNow" aria-label="Working now">{open.map(({item,top})=><li key={keyOf(item)} style={{top}}><NowCall app={app} run={item.run} worker={item.worker} work={item} call={item} since={item.start} took={clock(now-item.start)}/></li>)}</ul></div>
  </div><Legend used={used} handoff={moves.length>0}/></>
}

function Legend({used,handoff}:{used:Set<Kind>;handoff:boolean}){
  return <div className="laneLegend">{(Object.keys(kinds) as Kind[]).filter(k=>used.has(k)).map(k=>
    <span key={k}><i className={'call '+k}/>{kinds[k].label}</span>)}
    {handoff&&<span><svg width="18" height="12" aria-hidden><path className="handoff" d="M2 2C9 2 9 10 16 10"/></svg>Writer handoff</span>}</div>
}

type Line={key:string;at:number;step:number;icon:typeof Check;tone:string;run:ActivityRun;call?:ActivityCall;what:React.ReactNode;who?:string;work?:Work;took?:string}
const noteOf=(c:ActivityCall)=>c.notes>0&&<em>with {c.notes===1?'your note':c.notes+' notes'}</em>
function story(data:Activity):Line[]{
  const lines:Line[]=[]
  for(const run of data.runs){
    for(const c of run.calls){
      const k=kind(run,c), why=c.why&&': '+c.why
      // The timeline names who works, and a check says who wrote what it judged.
      if(k==='working'||k==='passed'||k==='failed')continue
      lines.push({key:run.run+c.step+c.role+c.worker,at:c.end??c.start,step:c.step,run,call:c,icon:kinds[k].icon,
        tone:k==='lost'?'bad':'dim',who:c.worker,work:c,took:took(c),
        what:c.outcome==='replied'?<>{c.role==='reader'?'Reviewed':'Proposed a change'} {noteOf(c)}</>:
          c.outcome==='quota'?'Ran out of quota':c.outcome==='declined'?'Declined':
          c.outcome==='rejected'?<>Sent an answer that could not be used{why}</>:c.outcome==='stopped'?<>Ended without an answer{why}</>:'Lost contact'})
    }
    for(const m of run.marks){
      // Whom a job came from had its last call before that, and whoever got it has the next one.
      const own=(id?:string)=>run.calls.filter(c=>c.worker===id),before=own(m.from).filter(c=>c.start<=m.at).at(-1),after=own(m.worker).find(c=>c.start>=m.at)
      const by=m.kind==='passed'||m.kind==='failed'?run.calls.find(c=>c.step===m.step&&kind(run,c)===m.kind):undefined
      lines.push({key:run.run+m.kind+m.at+m.step,at:m.at,step:m.step,run,call:by,who:by?.worker??m.worker??undefined,work:by??after,took:by&&took(by),
      icon:m.kind==='passed'?Check:m.kind==='failed'?X:m.kind==='paused'?Pause:ArrowRight,tone:m.kind==='passed'?'good':m.kind==='failed'?'warn':'dim',
      what:m.kind==='passed'?<>Passed its checks {by&&noteOf(by)}</>:m.kind==='failed'?<>Failed its checks on attempt {m.step} {by&&noteOf(by)}</>:
        m.kind==='paused'?'Paused':<>Moved from {workName(m.from??'',before??{})}</>})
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
  return <details className="awake"><summary className={trouble?'warnText':''}><Coffee size={16}/>{held===1?'Keeping 1 computer awake':'Keeping '+held+' computers awake'}{trouble>0&&', '+trouble+' may sleep'}</summary>
    <ul>{all.map(([name,state])=><li key={name}><span>{name}</span><span className={state==='held'?'good':['starting','allowed'].includes(state)?'secondary':'warnText'}>{awakeText[state]??state}</span></li>)}</ul></details>
}

/** Same phrases as `src/flow/places.rs`, in sentence case. */
const idleSays={
  no_job:'No job was waiting',
  open_issue:'No job was waiting, but open issues with the loop\'s label were there',
  no_fitting_job:'No waiting job may go there',
  limit:'Its allowance is used up',
  off:'Turned off',
  unreadable:'Nobody could read what is left of its allowance',
  unreachable:'Signed out or out of reach',
  full_disk:'The disk where it works is full',
  too_many_jobs:'As many jobs ran as the queue may run at once',
  waits_for_quicker:'The job waited for a quicker agent',
  stands_back:'A model of your own left the job to a plan that was only busy',
  gave_share:'The credit gave its share for the day',
  kept:'The last tenth of the plan is kept for judges and urgent jobs',
  yours:'What is left of its allowance stays for you',
  new_version:'The shift let its calls end for a new version of Spool',
  shift_ends:'The shift was over and only finished its jobs',
  paused:'The queue was paused',
  other:'For no reason that Spool knows',
  // A shift writes the phrases above. These are true while there is none, or it ends.
  nobody:'Nobody runs the queue',
  elsewhere:'Another computer works on the queue',
  no_more:'The queue starts no more jobs for now',
} as const
type IdleWhy=keyof typeof idleSays

function heldWhy(s:Snapshot,w:Worker):IdleWhy|null{
  if(w.off)return 'off'
  const why=blockedBy(s,w)
  if(/disk is full/.test(why))return 'full_disk'
  if(w.funding.paused||/^(?:quota exhausted|expired|group .* paused until)/.test(why))return 'limit'
  if(/^(?:missing|stale) observation|^collector/.test(why))return 'unreadable'
  if(w.signed_out||w.observation?.evidence==='signed_out'||w.observation?.state==='unavailable'||/signed_out|unreachable/.test(why))return 'unreachable'
  return null
}
function canTake(s:Snapshot,id:string){
  return Object.entries(s.actions).some(([name,a])=>(a.writer===id||a.readers.includes(id))&&Object.hasOwn(s.eligible_actions,name))
}
/** Why this place is idle, or nothing while it works, also for another agent of the same account. */
function idleWhy(s:Snapshot,id:string,w:Worker):string|null{
  if(s.idle_why){
    const key=s.idle_why[id]
    return key&&Object.hasOwn(idleSays,key)?idleSays[key as IdleWhy]:null
  }
  if(jobsOf(s,id).length||(!w.off&&w.funding.free_slots<1&&!w.funding.paused))return null
  if(s.queue.paused)return idleSays.paused
  const waiting=s.queue.jobs.some(j=>waits.includes(j.status))
  if(!waiting)return idleSays.no_job
  const held=heldWhy(s,w)
  if(held)return idleSays[held]
  if(elsewhere(s))return idleSays.elsewhere
  if(!running(s)||failing(s))return idleSays.nobody
  if(s.queue.stopping||s.queue.hold&&s.queue.hold.until>s.as_of)return idleSays.no_more
  return canTake(s,id)?idleSays.other:idleSays.no_fitting_job
}
function IdlePlaces({app}:{app:App}){
  const s=app.snapshot
  if(!s)return null
  const rows=(s.idle_why?Object.entries(s.idle_why).flatMap(([id,key])=>
    Object.hasOwn(idleSays,key)?[{id,why:idleSays[key as IdleWhy]}]:[]):[
    ...Object.entries(s.workers).flatMap(([id,w])=>{
      const why=idleWhy(s,id,w)
      return why?[{id,why}]:[]
    }),
    ...Object.keys(s.disabled_workers).map(id=>({id,why:idleSays.off})),
  ]).sort((a,b)=>workerName(a.id).localeCompare(workerName(b.id)))
  if(!rows.length)return null
  return <section aria-label="Idle places"><div className="sectionHead"><h2>Idle places</h2></div>
    <ul className="idleList">{rows.map(({id,why})=><li key={id}><WorkerLabel id={id}/><span>Idle</span><span className="idleWhy">{why}</span></li>)}</ul></section>
}

export function Live({app}:{app:App}){
  const [minutes,setMinutes]=useLasting<number>('live.minutes',60)
  const [more,setMore]=useLasting('live.more',false)
  const {data,failure}=useActivity(app,minutes)
  const lines=useMemo(()=>data?story(data):[],[data])
  const calls=data?data.runs.flatMap(run=>run.calls.map(c=>kind(run,c))):[], of=(k:Kind)=>calls.filter(c=>c===k).length
  const cost=data?spent(data.runs.flatMap(run=>run.calls)):''
  // One agent can have several calls at once.
  const active=new Set(data?.runs.flatMap(run=>run.calls.filter(c=>kind(run,c)==='working').map(c=>c.worker)))
  const working=of('working'), agents=active.size, results=[of('passed')&&of('passed')+' passed the checks',of('failed')&&of('failed')+' failed'].filter(Boolean).join(', ')
  const s=app.snapshot,awake=s?.queue.awake,current=s&&!staleQueue(s,app.readError)?s:null
  // A linked worker can be between calls. Don't repeat its job or call it at rest.
  const observed=(id:string)=>!failure&&active.has(id)||!!current&&jobsOf(current,id).length>0
  const reported=[...new Map((s?.accounts??[]).map(a=>[a.id,a])).values()].filter(a=>mateActive(a,app.now))
  const local=reported.filter(a=>!a.workers.some(observed))
  const outside=outsideWorking(app.outside,app.now),cloudReports=reportedCloudWorking(app.cloudReports,app.now)
  const external=outside.length>0||cloudReports.length>0
  const idle=external||reported.length?'No Spool calls at work':'All at rest'
  return <div className="view liveView">
    <h1>Live</h1>
    <div className="intro"><div>
      <p className="lead" role="status">{!data?failure?'No reading yet':'Reading recent work…':working?count(agents,'agent')+' at work'+(working>agents?' on '+count(working,'call'):''):idle}</p>
      {data&&<p>{!working&&app.snapshot?.queue.consumer_active&&'The queue is open. '}{calls.length?count(calls.length,'call')+' in '+inLast(minutes)+'.'+(results&&' '+results+'.'):'No call in '+inLast(minutes)+'.'}{cost&&' They took '+cost+'.'}</p>}</div>
      <AwakeChip awake={awake}/></div>
    {failure&&<div className="errorBox" role="alert">{failure} Spool keeps trying.{data&&' Below is the last reading.'}</div>}
    {(external||local.length>0)&&<section aria-label="Outside Spool activity"><div className="sectionHead"><h2>Outside Spool activity</h2></div><ActivityReports app={app} local={local} outside={outside} cloudReports={cloudReports}/></section>}
    <IdlePlaces app={app}/>
    {data&&<>
      <Hands app={app} data={data}/>
      <section aria-label="Calls"><div className="sectionHead"><h2>Spool graph</h2></div>
        <p className="caption">Observed agent calls by time. Outside activity is shown separately.</p><div className="filterRow">
        <div className="segmented" role="group" aria-label="Time range">{spans.map(m=><button key={m} aria-pressed={minutes===m} onClick={()=>setMinutes(m)}>{spanName(m)}</button>)}</div></div>
        {calls.length?<div className="lanePanel"><Lanes key={minutes} app={app} data={data} minutes={minutes}/></div>:
          <Empty icon={Radio} title={'No agent calls in '+inLast(minutes)} body="Run the queue and every call appears here as it happens. Open one to steer it."/>}
        {(data.truncated||data.unreadable>0)&&<p className="caption">{data.truncated&&'Only the most recent runs are shown. '}{data.unreadable>0&&count(data.unreadable,'run')+' could not be read.'}</p>}
        <CheckRail data={data} minutes={minutes}/></section>
      {lines.length>0&&<section><div className="sectionHead"><h2>What happened</h2></div>
        <ol className="story">{lines.slice(0,more?200:14).map(l=>{const Icon=l.icon
          const row=<><Icon size={16} className={l.tone}/><b title={runJob(l.run.run)}><JobName id={runJob(l.run.run)}/></b><span>{l.what}</span>
            <span className="storyWho">{l.who&&<WorkerLabel id={l.who} work={l.work??{}}/>}</span><small>{l.took}</small><time title={absolute(l.at)}>{time(l.at)}</time></>
          return <li key={l.key}>{l.call||l.run.job?<button onClick={()=>l.call?openTrace(app,l.run.run,l.call):openJob(app,l.run)}>{row}</button>:<div>{row}</div>}</li>})}</ol>
        {lines.length>14&&!more&&<button className="btn" onClick={()=>setMore(true)}>Show {Math.min(200,lines.length)-14} more</button>}</section>}
    </>}
  </div>
}
