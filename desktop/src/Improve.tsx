import { useRef, useState, type CSSProperties, type FormEvent, type KeyboardEvent } from 'react'
import { ArrowRight } from 'lucide-react'
import { elapsed } from './model'
import type { Operation } from './types'
import { useReport, type Report } from './useReport'
import type { App } from './useSpool'
import { Empty, MetricBar, Spin, WorkerLabel } from './ui'
import './improve.css'

type Change={job:string;area:string;angle:string;at:number;state:string;title?:string;why?:string;by?:string;judged_by?:string;commit?:string}
type Area={id:string;landed:number;closed:number;resting:boolean}
type Worker={id:string;landed:number;closed:number}
type Delivery={stage?:string;commit?:string;number?:number;url?:string;why?:string;merged?:number;then?:string;released?:string}
type Loop=Report&{
  as_of:number;paused:boolean;running:boolean;waiting:number;noted?:string;branch?:string|null
  landed:number;refused:number;nothing:number;broke:number;overtaken:number;granted_units:number;lines:number
  open:Change[];landings:Change[];refusals:Change[];workers:Worker[];areas:Area[];delivery:Delivery
}

const totals:[keyof Loop,string][]=[['landed','Landed'],['refused','Refused'],['nothing','No change'],['broke','Failed checks'],['overtaken','Overtaken'],['granted_units','Calls'],['lines','Lines of code']]

function areaOk(value:string,known:string[]){
  if(known.length)return known.includes(value)
  return value.length>0&&value.length<=32&&!value.startsWith('-')&&/^[\w-]+$/.test(value)
}
function started(row:Loop){
  return row.paused||row.waiting>0||row.open.length>0||row.areas.length>0||totals.some(([key])=>Number(row[key])>0)
}
function doing(row:Loop){
  if(row.paused)return 'Paused. Work already out can finish. New requests wait until you continue.'
  if(row.open.length)return row.open.map(item=>{
    const verb=item.state==='writing'?'Writing':item.state==='judging'?'In review':'Checking it against the project'
    return verb+' '+item.area
  }).join('. ')+'.'
  if(row.running)return 'Looking for the next change.'
  if(row.waiting)return row.waiting+' '+(row.waiting===1?'idea':'ideas')+' waiting. The loop is not running. Start it with spool improve run.'
  if(row.areas.length>0&&row.areas.every(item=>item.resting))return 'Every area is resting. It starts again when the files in an area change.'
  return 'The loop is not running. Start it with spool improve run.'
}
function checks(d:Delivery){
  if(d.stage==='checking')return d.why||'Running'
  if(d.stage==='failing')return d.why||'Failed'
  if(d.stage==='closed')return 'Closed'
  if((d.merged??0)>0&&(d.stage??'idle')==='idle')return 'Passed'
  return 'Not started'
}
const signed=(n:number)=>n>0?'+'+n:n<0?'\u2212'+-n:'0'
function when(at:number){return new Date(at*1000).toISOString()}
function short(value?:string){return value?value.slice(0,7):''}
function daysOf(rows:Change[]){
  const counts=new Map<string,number>()
  for(const row of rows){const key=when(row.at).slice(0,10);counts.set(key,(counts.get(key)??0)+1)}
  return [...counts].sort(([a],[b])=>a<b?-1:1).map(([key,count])=>({key,count}))
}

function Rate({landed,closed}:{landed:number;closed:number}){
  if(!closed)return <span className="secondary">None yet</span>
  return <div className="barCell"><MetricBar value={landed*100/closed}/><b>{landed} of {closed}</b></div>
}
function Chart({rows}:{rows:Change[]}){
  const days=daysOf(rows)
  const [focus,setFocus]=useState(Math.max(0,days.length-1))
  const refs=useRef<(HTMLButtonElement|null)[]>([])
  if(!days.length)return <p className="caption">The chart fills after a change is committed.</p>
  const index=Math.min(focus,days.length-1)
  const max=Math.max(...days.map(day=>day.count))
  function move(event:KeyboardEvent,next:number){
    event.preventDefault()
    const at=Math.max(0,Math.min(days.length-1,next))
    setFocus(at)
    refs.current[at]?.focus()
  }
  function keys(event:KeyboardEvent){
    if(event.key==='ArrowRight'||event.key==='ArrowDown')move(event,index+1)
    else if(event.key==='ArrowLeft'||event.key==='ArrowUp')move(event,index-1)
    else if(event.key==='Home')move(event,0)
    else if(event.key==='End')move(event,days.length-1)
  }
  return <div className="imChart" role="group" aria-label="Landed changes over time" onKeyDown={keys}>
    {days.map((day,at)=><button type="button" key={day.key} ref={el=>{refs.current[at]=el}} tabIndex={at===index?0:-1}
      aria-label={day.key+', '+day.count+' landed'}>
      <b>{day.count}</b>
      <i className="imBar" aria-hidden style={{height:Math.max(6,Math.round(day.count/max*64))+'px'} as CSSProperties}/>
      <span>{day.key.slice(5)}</span>
    </button>)}
  </div>
}
function Commit({value}:{value?:string}){
  return value?<code title={value}>{short(value)}</code>:<span className="secondary">None</span>
}
function Rows({label,rows,now,refused=false}:{label:string;rows:Change[];now:number;refused?:boolean}){
  const list=[...rows].reverse()
  return <section><div className="sectionHead"><h2>{label}</h2><span className="secondary">{list.length}</span></div>
    {list.length?<div className="tableWrap"><table aria-label={label}>
      <thead><tr><th>Title</th><th>Area</th>{refused&&<th>Why</th>}<th>Writer</th><th>Reviewer</th>{!refused&&<th>Commit</th>}<th>When</th></tr></thead>
      <tbody>{list.map(row=>{
        const title=row.title||row.job
        return <tr key={row.job+row.at+row.state}>
          <td title={title}>{title}</td><td>{row.area}</td>
          {refused&&<td className="imWhy">{row.why||'No reason recorded'}</td>}
          <td><WorkerLabel id={row.by}/></td><td><WorkerLabel id={row.judged_by}/></td>
          {!refused&&<td><Commit value={row.commit}/></td>}
          <td><time dateTime={when(row.at)}>{elapsed(row.at,now)}</time></td>
        </tr>})}
      </tbody>
    </table></div>:<p className="caption">{refused?'Nothing has been refused.':'Nothing has landed.'}</p>}
  </section>
}

export function Improve({app}:{app:App}){
  const trusted=!!app.session?.access.trusted
  const report=useReport<Loop>(app,trusted?{op:'improve'}:null,4000)
  const [fresh,setFresh]=useState<Loop|null>(null)
  const [area,setArea]=useState('')
  const [text,setText]=useState('')
  const [note,setNote]=useState('')
  const [formError,setFormError]=useState('')
  const [acting,setActing]=useState(false)
  const hash=app.snapshot?.pool_sha256
  const live=report.data
  const shown=fresh&&fresh.pool_sha256===hash&&(!live||fresh.as_of>=live.as_of)?fresh:live
  async function mutate(op:Operation,done?:(row:Loop)=>void){
    setActing(true);setFormError('')
    try{
      const row=await app.call<Loop>(op)
      if(row.pool_sha256!==hash)throw Error('Factory changed. Reopen its pool before continuing.')
      setFresh(row);done?.(row)
    }catch(err){setFormError(err instanceof Error?err.message:String(err))}
    finally{setActing(false)}
  }
  if(!trusted)return <div className="view improve"><h1>Improve</h1>
    <div className="reviewAccess"><p>Review this factory before sending it an idea or pausing the loop.</p>
      <button className="link" onClick={()=>app.open({type:'access'})}>Review access <ArrowRight size={15}/></button></div></div>
  const ids=shown?.areas.map(item=>item.id)??[]
  const chosen=ids.length?ids.includes(area)?area:ids[0]:area
  const ready=!!shown&&areaOk(chosen,ids)&&[...text.trim()].length>3
  function send(event:FormEvent){
    event.preventDefault()
    if(!ready||acting)return
    void mutate({op:'improveIdea',area:chosen,text:text.trim()},row=>{setText('');if(row.noted)setNote('It goes first for '+row.noted+'.')})
  }
  const bare=!!shown&&!started(shown)
  const delivery=shown?.delivery??{}
  const link=delivery.url&&/^https?:\/\//.test(delivery.url)?delivery.url:''
  return <div className="view improve">
    <div className="intro"><div><h1>Improve</h1>
      <p>{shown?'Recorded '+elapsed(shown.as_of,app.now):'The improvement loop for this pool'}</p></div>
      <div className="imActions">
        <button type="button" className="btn" aria-label="Refresh improvement record" disabled={!trusted||report.busy||acting} onClick={()=>void report.load({op:'improve'})}>Refresh</button>
        <button type="button" className="btn" aria-pressed={!!shown?.paused} disabled={!shown||acting} onClick={()=>shown&&void mutate({op:'improveHold',paused:!shown.paused})}>{shown?.paused?'Continue':'Pause'}</button>
      </div></div>
    {report.error&&<div className="errorBox" role="alert">{report.error} Run spool improve status. If the record is damaged, move .spool/improve aside and start again.</div>}
    {formError&&<div className="errorBox" role="alert">{formError}</div>}
    {!shown&&!report.error&&<Spin text="Reading the improvement record."/>}
    {shown&&<>
      {( !bare||shown.paused)&&<p className="imNow" role="status">{doing(shown)}{shown.branch?' Branch '+shown.branch+'.':''}</p>}
      {bare&&<Empty title="Nothing is improving yet" body="Add improve.json beside the pool, then run spool improve run. An idea typed below waits at the front until the loop starts."/>}
      {!bare&&<>
        <div className="imStats" aria-label="Totals">{totals.map(([key,label])=><div key={label}><span>{label}</span><b>{key==='lines'?signed(shown.lines):Number(shown[key])}</b></div>)}</div>
        <section aria-label="Delivery"><div className="sectionHead"><h2>Delivery</h2></div>
          <dl className="imDelivery">
            <div className={link?'done':''}><dt>Pull request</dt><dd>{link?<a href={link} target="_blank" rel="noreferrer">{delivery.number?'Pull request '+delivery.number:link}</a>:'None yet'}</dd></div>
            <div className={delivery.stage==='failing'?'bad':delivery.stage==='checking'?'now':delivery.merged?'done':''}><dt>Checks</dt><dd>{checks(delivery)}</dd></div>
            <div className={delivery.merged?'done':''}><dt>Merged</dt><dd>{delivery.merged?<>{delivery.merged} merged {delivery.commit&&<Commit value={delivery.commit}/>}</>:'Not merged'}</dd></div>
            <div className={delivery.released?'done':delivery.then?'now':''}><dt>Released</dt><dd>{delivery.released?<Commit value={delivery.released}/>:delivery.then?'Running the release':'Not released'}</dd></div>
          </dl>
          {!link&&<p className="caption">Add ship to improve.json to open a pull request, merge when checks pass, and run the release.</p>}
        </section>
        <section><div className="sectionHead"><h2>Landed over time</h2></div><Chart rows={shown.landings}/></section>
        <div className="imSplit"><Rows label="Landed" rows={shown.landings} now={app.now}/><Rows label="Refused" rows={shown.refusals} now={app.now} refused/></div>
        <div className="imSplit">
          <section><div className="sectionHead"><h2>Areas</h2></div>
            <div className="tableWrap"><table aria-label="Areas"><thead><tr><th>Area</th><th>Landed</th></tr></thead>
              <tbody>{shown.areas.map(item=><tr key={item.id}><td>{item.id}</td><td><Rate landed={item.landed} closed={item.closed}/></td></tr>)}</tbody></table></div>
          </section>
          <section><div className="sectionHead"><h2>Workers</h2></div>
            {shown.workers.length?<div className="tableWrap"><table aria-label="Workers"><thead><tr><th>Worker</th><th>Landed</th></tr></thead>
              <tbody>{shown.workers.map(item=><tr key={item.id}><td><WorkerLabel id={item.id}/></td><td><Rate landed={item.landed} closed={item.closed}/></td></tr>)}</tbody></table></div>
              :<p className="caption">No worker has finished a change.</p>}
          </section>
        </div>
      </>}
      <form className="imForm" onSubmit={send}>
        <div className="sectionHead"><h2>Your idea</h2></div>
        <label className="imField"><span>Area</span>
          {ids.length?<select value={chosen} onChange={event=>setArea(event.target.value)}>{ids.map(id=><option key={id}>{id}</option>)}</select>
            :<input value={area} maxLength={32} autoCapitalize="off" autoCorrect="off" spellCheck={false} onChange={event=>setArea(event.target.value)}/>}
        </label>
        <label className="imField"><span>Idea</span>
          <textarea value={text} maxLength={2000} onChange={event=>setText(event.target.value)}/>
        </label>
        <div className="imActions"><button className="btn primary" disabled={!ready||acting}>Put this idea first</button></div>
        {note&&<p className="imNoted" role="status">{note}</p>}
        <p className="caption">It is asked before the usual questions for that area.</p>
      </form>
    </>}
  </div>
}
