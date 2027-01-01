import { memo, useMemo, useState, type KeyboardEvent, type ReactNode } from 'react'
import { Bot, Box, ChevronsDownUp, ChevronsUpDown, CircleAlert, Cloud, Cpu, Laptop, Monitor, Server } from 'lucide-react'
import { glance, lacks, mateAllowance, mateActive, mateWork, spoken, tightest, said, mood } from './accounts'
import { Brand, brandKey } from './brands'
import { freshCompute, type ComputeReport, type ComputeSample } from './Compute'
import { bestMode, inventory, stateOf, tally, type ModelNow, type Row } from './inventory'
import { duration, effortSays, jobName, jobsOf, modes, nextStatus, staleQueue, targetLabel, targetReady, tones, type Mode } from './model'
import { outsideOf } from './Outside'
import { AccountTip } from './Pool'
import { bytes } from './Storage'
import { useTip } from './Tip'
import type { Account, ExecutionTarget, Limit, Outside, Snapshot } from './types'
import { Dot, IconButton, Mark, useWidth, WorkerMark } from './ui'
import { useReport } from './useReport'
import type { App } from './useSpool'
import './topology.css'

// The fleet as threads: Spool sends work to a computer or a declared execution target, a tool runs it
// and the tool calls a model. Every link is a worker of this pool. A thread
// is as thick as the allowance behind it, and moves only during a call. What the person
// does with an account outside Spool runs from this computer to it, not from Spool.
type Spot={key:string;column:0|1|2;name:string;model?:ModelNow;query:string;rows:Row[];y:number;target?:ExecutionTarget}
type Wire={key:string;from:Spot;to:Spot;rows:Row[]}

const clamp=(low:number,value:number,high:number)=>Math.min(high,Math.max(low,value))
const card=60,pill=52,tallest=600
function draw(rows:Row[],s:Snapshot){
  const target=(r:Row)=>s.workers[r.worker!]?.target??undefined
  const destination=(r:Row)=>target(r)?targetLabel(target(r)!):r.host!
  const spots=new Map<string,Spot>(),wires=new Map<string,Wire>()
  const spot=(column:Spot['column'],name:string,query:string,row:Row,t?:ExecutionTarget)=>{
    const key=JSON.stringify(t?[column,t.kind,t.provider,t.accelerator??null,column===0?'':query]:[column,query]),at=spots.get(key)??{key,column,name,query,rows:[],y:0,target:t}
    at.rows.push(row);spots.set(key,at);return at
  }
  const wire=(from:Spot,to:Spot,row:Row)=>{
    const key=from.key+to.key,at=wires.get(key)??{key,from,to,rows:[]}
    at.rows.push(row);wires.set(key,at)
  }
  // An account, or a tool that needs none, has a card on each computer while those
  // fit on a screen. In a large fleet it has one card, and its threads say where it runs.
  const who=(r:Row)=>r.account??r.tool,through=(r:Row)=>[r.account,r.tool].filter(Boolean).map(text=>'"'+text+'"').join(' ')
  const here=(r:Row)=>through(r)+(target(r)?'':' "'+r.host+'"'),shared=new Set(rows.map(here)).size>9
  const local=(r:Row)=>target(r)?2:Number(r.host!=='This computer')
  for(const row of [...rows].sort((a,b)=>local(a)-local(b)||destination(a).localeCompare(destination(b))||who(a).localeCompare(who(b)))){
    const t=target(row),host=spot(0,destination(row),'"'+destination(row)+'"',row,t),tool=spot(1,who(row),shared?through(row):here(row),row,t)
    wire(host,tool,row)
    for(const m of row.models??[]){
      const model=spot(2,m.name,'"'+m.words+'"',row)
      model.model=m;wire(tool,model,row)
    }
  }
  const [hosts,tools,models]=[0,1,2].map(c=>[...spots.values()].filter(s=>s.column===c)),ties=[...wires.values()]
  if(shared)tools.sort((a,b)=>a.name.localeCompare(b.name))
  let y=0
  tools.forEach((tool,i)=>{if(i)y+=card+(shared||destination(tools[i-1].rows[0])===destination(tool.rows[0])?0:14);tool.y=y})
  const step=models.length*card>y+card?pill:card,tall=Math.max(y,(models.length-1)*step,(hosts.length-1)*card)
  for(const tool of tools)tool.y+=(tall-y)/2
  // The others sit level with the tools they are tied to. Those that would
  // overlap move apart by the same amount on both sides.
  const settle=(list:Spot[],step:number)=>{
    const runs:{sum:number;n:number}[]=[]
    list.forEach((s,i)=>{
      runs.push({sum:s.y-i*step,n:1})
      for(let b=runs.at(-1)!,a=runs.at(-2);a&&a.sum/a.n>=b.sum/b.n;b=a,a=runs.at(-2)){a.sum+=b.sum;a.n+=b.n;runs.pop()}
    })
    runs.flatMap(({sum,n})=>Array<number>(n).fill(sum/n)).forEach((y,i)=>{list[i].y=clamp(0,y,tall-(list.length-1)*step)+i*step})
  }
  for(const n of [...hosts,...models]){
    const near=ties.flatMap(w=>w.from===n?w.to:w.to===n?w.from:[])
    n.y=near.reduce((sum,t)=>sum+t.y,0)/near.length
  }
  models.sort((a,b)=>a.y-b.y||a.name.localeCompare(b.name))
  settle(hosts,card);settle(models,step)
  const list=[...hosts,...tools,...models]
  for(const s of list)s.y+=38
  return {spots:list,wires:ties,shared,height:Math.max(tall+76,150)}
}

function columns(width:number,models:boolean,shared:boolean){
  const size=[clamp(112,width*.22,220),clamp(166,width*(shared?.24:models?.27:.4),320),models?clamp(120,width*(shared?.22:.26),210):0]
  // Threads that cross get twice the room.
  const wide=shared?2:1,gap=(width-72-size[0]-size[1]-size[2])/(wide+(models?2:1))
  const left=[72+gap,72+gap*(1+wide)+size[0],width-size[2]]
  return left.map((x,i)=>({x,end:x+size[i],width:size[i]}))
}
function bend(x:number,y:number,x2:number,y2:number){
  const k=(x+x2)/2
  return 'C'+k+' '+y+' '+k+' '+y2+' '+x2+' '+y2
}
const agents=(n:number)=>n===1?'1 agent':n+' agents'
const systems={macos:'apple',linux:'linux',windows:'windows'} as const
const hostId=(name:string)=>name==='This computer'?'local':name
const unread='This computer was not read.'
const notRead='Not read'
type Reading={label:string;detail:string}|null

function ComputerTip({name,sample,reading,runs}:{name:string;sample:ComputeSample|null;reading:Reading;runs:string}){
  if(!sample||reading)return <div className="accountTip"><header><Monitor size={20}/><span><b>{name}</b><small>{reading?.detail??unread}</small></span></header></div>
  const mark=systems[sample.platform]
  const load=sample.load_1m!=null?sample.load_1m.toFixed(2):sample.cpu_busy_bps!=null?(sample.cpu_busy_bps/100).toFixed(0)+'% busy':null
  const disk=sample.disk_available_bytes??sample.disk_free_bytes
  return <div className="accountTip">
    <header>{mark?<Brand id={mark} size={20}/>:<Monitor size={20}/>}<span><b>{sample.model??name}</b>
      <small>{[name,sample.processor].filter(Boolean).join(', ')}</small></span></header>
    <p>{[sample.processor&&'Processor '+sample.processor,sample.cpu_threads+' cores',
      'Memory '+bytes(sample.ram_total_bytes),
      sample.ram_available_bytes!=null&&bytes(sample.ram_available_bytes)+' of memory left',
      disk!=null&&bytes(disk)+' of disk left',
      load&&'Load '+load,
      runs&&'Runs '+runs,
      sample.spool&&'Spool '+sample.spool].filter(Boolean).join('. ')}.</p>
  </div>
}

function MapSpot({n,i,active,query,s,now,current,sample,reading,slim,at,faded,say,onPick,setOver,setActive}:{
  n:Spot;i:number;active:string|null;query:string;s:Snapshot;now:number;current:boolean
  sample:ComputeSample|null;reading:Reading
  slim:boolean;at:{x:number;width:number};faded:string
  say:(n:Spot)=>{mode:Mode;state:string;brief:string;text:string;since?:string;bad?:Row[];own?:{words?:string;say?:string;agents:number;tip?:ReactNode}}
  onPick:(query:string)=>void;setOver:(n:Spot|null)=>void;setActive:(key:string)=>void
}){
  const {mode,state,brief,text,since,bad=[],own:you}=say(n),on=new Set(n.rows.map(r=>r.host)),look=tally(bad)
  const [first]=n.rows,own=first.kind==='local'
  const tool=n.column===1&&first.account&&first.tool!==first.account?'through '+first.tool:''
  const maker=n.column===2?brandKey(n.model?.mark??n.name)??(own?brandKey(first.mark):null):own?brandKey(n.name):null
  const account=n.column===1?accountFor(s,first):undefined
  const target=n.column===0?n.target:undefined
  const layout=n.column===2?' tpModel':n.column===1&&at.width<200?' tpNarrow':''
  const launches=[...on].join(', '),targetKind=target?.kind==='computer'?'Computer use target':'Cloud execution target'
  const model=n.column===0&&!target?sample?.model:null
  const known=n.column===0&&!target&&!!sample&&!reading
  const os=known&&sample?systems[sample.platform]:null
  const Icon=n.column===2?Cpu:n.column===1?Box:target?(target.kind==='computer'?Monitor:Cloud):n.name==='This computer'?Laptop:Server
  // Where its level comes from is known of an agent that is set to it, and not of one that has it for one call.
  const set=n.column===2?n.rows.find(r=>r.model===n.model?.words):undefined
  const title=n.column===2?[n.name,n.model?.more,n.model?.model,set?.worker&&effortSays(set.worker,set.tool)].filter(Boolean).join('\n')
    :target?[targetKind,n.name,state,text,'Launch host: '+launches,'No machine capacity inferred'].filter(Boolean).join('\n')
    :n.column===0?[model??n.name,n.name,known?sample?.processor:reading?.detail??unread,text].filter(Boolean).join('\n')
    :[n.name,tool,state,text,since,look,you?.words,you?.say].filter(Boolean).join(', ')
  const tip=useTip(()=>target?<div className="accountTip"><header><Icon size={20}/><span><b>{n.name}</b><small>{targetKind}</small></span></header><p>{state}. {text}. Launch host: {launches}. The route is declared by the pool. A reported session belongs to its worker; its actual provider machine and capacity are not observed.</p></div>:n.column===0?<ComputerTip name={n.name} sample={sample} reading={reading} runs={agents(n.rows.length)}/>
    :<AccountTip s={s} a={account!} now={now} used={false} queueCurrent={current} outside={you?.tip}/>,!(n.column===0||account))
  return <button data-spot={i} data-os={os??undefined} data-target={target?.kind} tabIndex={n.key===active?0:-1} className={'tpSpot tp-'+mode+layout+faded}
    style={{left:at.x,top:n.y,width:at.width}} aria-pressed={!!query&&query===n.query}
    aria-label={[target?targetKind+', '+n.name:n.column===2?n.model?.words:n.name,model,tool,n.column===1?(n.target?'launch host '+launches:'on '+(on.size>1?on.size+' computers':first.host)):target?'launch host '+launches:'',n.column===2?'used by '+agents(n.rows.length):text,state,since,look,n.column===0&&!target&&!known?(reading?.label??notRead).toLowerCase():'',you?.words,you?.say].filter(Boolean).join(', ')}
    title={title} {...tip} onPointerEnter={()=>setOver(n)} onFocus={()=>{setActive(n.key);setOver(n)}} onBlur={()=>setOver(null)} onClick={()=>onPick(query===n.query?'':n.query)}>
    {!n.column&&slim?null:n.column===0?(os?<Brand id={os} size={16}/>:<Icon size={16}/>):n.column===1&&!(own&&first.model)?<WorkerMark id={first.worker!} of="account" size={20}/>:maker?<Brand id={maker} size={n.column===1?20:16}/>:<Icon size={n.column===1?20:16}/>}
    <span><b>{n.column===0?(model??n.name):n.name}</b>{n.column===0&&!target&&(model||!known)?<small>{model?(!known?(reading?.label??notRead)+', ':'')+n.name:reading?.label??notRead}{text&&!slim&&<>, <i>{text}</i></>}</small>
      :(state||text||you)&&<small>{state&&<em className={tones[mode]}><Dot tone={tones[mode]}/>{you?brief.replace(/ until .*/,''):brief}</em>}{you?<><em className="blue"><Dot tone="blue"/>You</em>{you.agents>0&&!slim&&<em><Bot size={12}/>{you.agents}</em>}</>:text&&!(state&&slim)&&<i>{text}</i>}</small>}</span>
    {look&&<em className="warn"><CircleAlert size={12}/>{bad.length}</em>}
  </button>
}

/** A balance or a teammate can be known without a worker route. No invented wire. */
export const mapAccount=(a:Account)=>['Organization','API credit','Persistent agent'].includes(a.kind)
function accountFor(s:Snapshot,r:Row){
  const all=s.accounts??[],owners=all.filter(a=>r.worker&&a.workers.includes(r.worker))
  if(owners.length===1)return owners[0]
  // An explicit ID can resolve multiple memberships; a display name cannot.
  if(owners.length>1){const byId=owners.filter(a=>a.id===r.account);return byId.length===1?byId[0]:undefined}
  // Some workers only provide an account name. Do not choose between duplicate
  // names, or a name that collides with a different account's ID.
  const named=all.filter(a=>r.account&&(a.id===r.account||a.name===r.account))
  return named.length===1?named[0]:undefined
}
const readingWarning=(l:Limit|undefined,now:number)=>l&&(l.read_at!=null&&l.read_at>now?'Reading clock ahead, not current':l.state==='old'?'Last reading, not current':(l.resets_at??l.ends_at??Infinity)<=now&&l.state==='current'?'Reading expired':null)
function UnroutedAccount({app,s,a}:{app:App;s:Snapshot;a:Account}){
  const now=app.now,allowance=mateAllowance(a,s.accounts,false,now),l=tightest(a)
  const {known,word}=glance(a,now,false,0,allowance)
  const parent=s.accounts?.find(o=>o.id===a.uses),sharedWarning=readingWarning(parent&&tightest(parent),now)
  const warning=readingWarning(l,now)??(!l&&sharedWarning?'Shared allowance: '+sharedWarning:undefined)
  const balance=warning??(l?(l.state==='unread'?'Not read':said(l,false)):allowance?.says)
  // Do not repeat an expired/future amount as if it were spendable in the accessible name.
  const facts=warning?mateWork(a,now):spoken(a,now,false,allowance).replace(a.name+', ','')
  const presence=a.kind==='Persistent agent'&&(mateActive(a,now)?'Owner-local activity report':mood(a,now))
  const help=lacks(a)?.[0]
  const detail=[presence||(warning?help:known||word), presence&&help, balance].filter(Boolean).join(', ')||'Not read'
  const tip=useTip(()=><>{(warning||sharedWarning)&&<p className="warn">{warning??('Shared allowance: '+sharedWarning)}. Any amounts below for that reading are historical or unconfirmed.</p>}<AccountTip s={s} a={a} now={now} used={false} queueCurrent={!staleQueue(s,app.readError)}/></>)
  return <button className="tpAccount" data-map-account={a.id} aria-label={[a.name,detail,facts,'No observed worker route. Show usage'].filter(Boolean).join(', ')} {...tip} onClick={()=>app.navigate('usage')}>
    <Brand id={a.mark??'local'} size={20}/><span><b>{a.name}</b><small>{detail}</small></span>
  </button>
}

type Props={app:App;s:Snapshot;outside:Outside[];query?:string;shown?:Set<string>;onPick:(query:string)=>void;onQueue:()=>void}
export const FleetMap=memo(function FleetMap({app,s,outside,query='',shown,onPick,onQueue}:Props){
  const current=!staleQueue(s,app.readError),status=current?nextStatus(s):'Unknown'
  const targetCalls=(r:Row)=>{const w=s.workers[r.worker!],t=w?.target;return t&&current?jobsOf(s,r.worker!).filter(j=>j.calling?.workers.includes(r.worker!)&&(j.away?t.kind==='hosted_session':targetReady(s,w))):[]}
  const rows=useMemo(()=>inventory(s,null,Math.max(s.as_of,app.now)).filter(r=>r.worker&&!r.disabled).map(r=>{
    const w=s.workers[r.worker!]
    return r.mode==='working'&&(!current||w?.target&&!targetCalls(r).length)?{...r,mode:'unread' as const,state:'Activity unconfirmed'}:r
  }),[s,app.now,current])
  const unrouted=useMemo(()=>{const routed=new Set(rows.map(r=>accountFor(s,r)?.id));return [...new Map((s.accounts??[]).filter(a=>mapAccount(a)&&!routed.has(a.id)).map(a=>[a.id,a])).values()]},[rows,s])
  const {spots,wires,shared,height:wideHeight}=useMemo(()=>draw(rows,s),[rows,s])
  /** By worker, what the person does with its account outside Spool. A session is on this computer only. */
  const yours=useMemo(()=>new Map(rows.filter(r=>r.host==='This computer'&&!s.workers[r.worker!]?.target).flatMap(r=>{
    const account=s.accounts?.find(a=>a.workers.includes(r.worker!)),now=app.now
    const own=account&&outsideOf({outside,snapshot:s,now},account.id)
    return own?.live?[[r.key,own] as const]:[]
  })),[rows,outside,s,app.now])
  const [box,width]=useWidth<HTMLDivElement>(900)
  const [active,setActive]=useState<string|null>(null),[over,setOver]=useState<Spot|null>(null),[open,setOpen]=useState(false)
  const activeSpot=spots.find(n=>n.key===active)?.key??spots[0]?.key??null
  const {data:compute,error:computeError}=useReport<ComputeReport>(app,{op:'compute',refresh:false},15000)
  // When the page is narrower than the three-column map, turn its columns into
  // successive groups. The threads follow the left gutter rather than cutting
  // through the cards. The same nodes, links and keyboard order remain available.
  const compact=width<548,compactY=new Map<string,number>()
  let lastY=102
  if(compact)spots.forEach((n,i)=>{
    if(i)lastY+=card+(n.column===spots[i-1].column?0:14)
    compactY.set(n.key,lastY)
  })
  const y=(n:Spot)=>compactY.get(n.key)??n.y
  const height=compact?lastY+38:wideHeight,mid=compact?32:height/2,slim=width<700&&!compact
  const place=compact?[0,1,2].map(()=>({x:60,end:width-4,width:Math.max(0,width-64)})):columns(width,spots.some(n=>n.column===2),shared)
  const route=(from:Spot,to:Spot)=>compact
    ?'M'+place[from.column].x+' '+y(from)+'C'+(from.column===0?22:40)+' '+y(from)+' '+(from.column===0?22:40)+' '+y(to)+' '+place[to.column].x+' '+y(to)
    :'M'+place[from.column].end+' '+y(from)+bend(place[from.column].end,y(from),place[to.column].x,y(to))
  const spoolRoute=(n:Spot)=>compact?'M29 '+(mid+38)+'C8 '+(mid+38)+' 8 '+y(n)+' '+place[n.column].x+' '+y(n)
    :'M58 '+mid+bend(58,mid,place[n.column].x,y(n))
  // The last writer still owns a running job while its checks run between calls.
  const onCall=(r:Row)=>r.mode==='working'&&jobsOf(s,r.worker!).some(j=>j.calling)
  const live=rows.filter(onCall),used=new Set<Mode>(rows.map(r=>r.mode==='busy'?'ready':r.mode))
  const lit=over&&new Set(over.rows.map(r=>r.key))
  const faded=(list:Row[])=>(lit&&!list.some(r=>lit.has(r.key)))||(shown&&!list.some(r=>shown.has(r.worker!)))?' tpFade':''
  const at=(n:Spot)=>place[n.column]
  /** The state that matters most, what else needs a look, and what is going on. */
  function say({column,model,rows,target}:Spot){
    const [row]=rows,mode=bestMode(rows),same=rows.filter(r=>r.mode===mode),all=same.length===rows.length
    const jobs=current?[...new Set(rows.flatMap(r=>s.workers[r.worker!]?.target?targetCalls(r):jobsOf(s,r.worker!)))].filter(j=>j.calling):[]
    if(column===0&&target){
      const calls=rows.flatMap(targetCalls),matched=rows.filter(r=>current&&!s.workers[r.worker!].off&&targetReady(s,s.workers[r.worker!])).length
      const state=calls.length?(calls.some(j=>j.away)?'Reported session':'Call recorded'):matched===rows.length?'Target matched':matched?'Some matched':'Target unconfirmed'
      return {mode:calls.length?'working' as const:matched?'ready' as const:'unread' as const,state,brief:state.replace('Target ','').replace('Reported session','Reported').replace('Call recorded','Call'),text:agents(rows.length)}
    }
    if(column===2)return {mode,state:'',brief:'',text:model?.more??''}
    const state=!column&&!jobs.length?'':mode==='working'&&!jobs.length?'Running checks'
      :all?stateOf(row):same.length+' of '+rows.length+' '+same[0].state.toLowerCase()
    const own=column?rows.map(r=>yours.get(r.key)).find(Boolean):undefined
    // Leave room for the allowance and the separate outside activity label.
    const brief=state==='Activity unconfirmed'&&(width<700||own)?'Unknown'
      :state==='Running checks'&&(place[1].width<240||own)?'Checks'
      :width<900?state.replace(/ of \d+/,''):state
    if(!column)return {mode,state,brief,text:state?'':agents(rows.length)}
    const bad=rows.filter(r=>tones[r.mode]==='warn'&&r.mode!==mode)
    const left=row.left?.old||row.left?.own||row.mode==='signin'||(row.mode==='limited'&&row.until)?'':row.left?.share==null?row.left?.text??'No limit set':row.left.text+' left'
    return {mode,state,brief,bad,own,text:jobs.length>1?jobs.length+' jobs':jobs.length?jobName(jobs[0].id):rows.length===1?left:all?agents(rows.length):'',
      since:jobs.length===1?'for '+duration(s.as_of-jobs[0].calling!.at):''}
  }
  function keys(e:KeyboardEvent){
    // The focused node may have moved to a new index while the fleet refreshed.
    // The central Spool button is not part of the roving map navigation.
    const at=Number((e.target as HTMLElement).closest<HTMLElement>('[data-spot]')?.dataset.spot)
    const from=spots[at],side=({ArrowRight:1,ArrowLeft:-1} as Record<string,number>)[e.key]??0,step=({ArrowDown:1,ArrowUp:-1} as Record<string,number>)[e.key]??0
    if(!from||(!side&&!step))return
    e.preventDefault()
    const next=side?spots.findIndex(n=>n.column===from.column+side&&n.rows.some(r=>from.rows.includes(r))):spots[at+step]?.column===from.column?at+step:-1
    if(next>=0)box.current!.querySelector<HTMLElement>('[data-spot="'+next+'"]')?.focus()
  }
  return <div className="tpMap">
    <div className="tpScroll" style={{maxHeight:open?undefined:tallest}} hidden={!rows.length}>
      <div className="tpBox" ref={box} style={{height,minWidth:0}} role="group" aria-label="Fleet map. The arrow keys move between computers, execution targets, tools and models." onKeyDown={keys} onPointerLeave={()=>setOver(null)}>
        <svg width={width} height={height} aria-hidden>
          {spots.filter(n=>n.column===0).map(n=><path key={n.key} className={'tpWire'+faded(n.rows)} d={spoolRoute(n)}/>)}
          {wires.map(({key,from,to,rows:list})=>{
            const share=list.find(r=>r.left?.share!=null)?.left?.share
            return <path key={key} className={'tpWire tp-'+bestMode(list)+faded(list)} strokeWidth={1.4+(share??0)*(shared?.012:.026)}
              d={route(from,to)}/>
          })}
          {wires.filter(w=>w.to.column===1&&w.rows.some(r=>yours.has(r.key))&&!w.rows.some(onCall)).map(({key,from,to,rows:list})=>
            <g key={'you'+key} data-thread={list[0].mark} className={faded(list)}><path className="tpLive tpYou" d={route(from,to)}/></g>)}
          {live.map(row=>{
            // One thread from Spool to each model it calls. It passes behind the cards.
            const all=spots.filter(n=>n.rows.includes(row)),way=all.filter(n=>n.column<2),ends=all.filter(n=>n.column===2)
            const thread=(through:Spot[])=>compact?through.map((n,i)=>i?route(through[i-1],n):spoolRoute(n)).join(' '):through.reduce<{d:string;x:number;y:number}>((p,n,i,all)=>
              ({d:p.d+bend(p.x,p.y,at(n).x,n.y)+'H'+(at(n).end-(i===all.length-1?20:0)),x:at(n).end,y:n.y}),{d:'M58 '+mid,x:58,y:mid}).d
            const path=ends.length?ends.map(n=>thread([...way,n])).join(' '):thread(way)
            return <g key={row.key} data-thread={row.mark} className={faded([row])}><path className="tpLive" d={path}/></g>
          })}
        </svg>
        <button className="tpSpool" style={{top:mid}} onClick={onQueue} aria-label={'Spool, '+status.toLowerCase()+'. Open the queue'}>
          <Mark size={38}/><small>{status}</small></button>
        {spots.map((n,i)=>{
          const host=n.column===0&&!n.target?compute?.machines[hostId(n.name)]:undefined
          const reading:Reading=n.column!==0||n.target?null:computeError?{label:'Read failed',detail:'The latest reading could not be loaded. Values are not current.'}
            :host?.scan_failed?{label:'Check failed',detail:'The last machine check failed. Values are not current.'}
            :!host?.sample?{label:notRead,detail:unread}
            :host.sample.observed_at>app.now?{label:'Clock ahead',detail:'Observation time is ahead of this clock.'}
            :!freshCompute(host,app.now)?{label:'Last reading',detail:'The last machine reading is historical.'}:null
          return <MapSpot key={n.key} n={compact?{...n,y:y(n)}:n} i={i} active={activeSpot} query={query} s={s} now={app.now} current={current}
            sample={host?.sample??null} reading={reading}
            slim={slim} at={at(n)} faded={faded(n.rows)} say={say} onPick={onPick} setOver={setOver} setActive={setActive}/>
        })}
      </div>
    </div>
    <div className="tpLegend">
      {(Object.keys(modes) as Mode[]).filter(m=>m==='working'?live.some(r=>!s.workers[r.worker!]?.target):used.has(m)).map(m=>
        <span key={m}><svg width="26" height="6" aria-hidden><path className={m==='working'?'tpLive':'tpWire tp-'+m} strokeWidth={2} d="M1 3H25"/></svg>{m==='working'?'On a call now':modes[m]}</span>)}
      {live.some(r=>s.workers[r.worker!]?.target)&&<span><svg width="26" height="6" aria-hidden><path className="tpLive" strokeWidth={2} d="M1 3H25"/></svg>Recorded target work</span>}
      {spots.some(n=>n.column===0&&n.target)&&<span>Cloud and computer use targets are declared routes, not measured machines. A matched probe is not a session.</span>}
      {yours.size>0&&<span>A thread that starts at this computer is your own work outside Spool.</span>}
      {rows.some(r=>r.left?.share!=null)&&<span>A thicker thread has more left.</span>}
      {height>tallest&&<><span className="push"/><IconButton icon={open?ChevronsDownUp:ChevronsUpDown} text={open?'Show less of the map':'Show the whole map'} run={()=>setOpen(!open)}/></>}
    </div>
    {!!unrouted.length&&<section className="tpUnrouted" aria-label="Accounts without observed worker routes">
      <header><b>Beyond worker routes</b><small>Credit and agent evidence, without an observed worker route.</small></header>
      <div onKeyDown={e=>{const step=e.key==='ArrowRight'?1:e.key==='ArrowLeft'?-1:0;if(!step)return
        const list=[...e.currentTarget.querySelectorAll<HTMLButtonElement>('.tpAccount')],i=list.indexOf(e.target as HTMLButtonElement)
        if(i<0)return;e.preventDefault();list[i+step]?.focus()}}>{unrouted.map(a=><UnroutedAccount key={a.id} app={app} s={s} a={a}/>)}</div>
    </section>}
  </div>
})
