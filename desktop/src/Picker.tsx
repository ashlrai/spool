import { useEffect, useLayoutEffect, useRef, useState, type KeyboardEvent } from 'react'
import { Check, ChevronDown, Search } from 'lucide-react'
import { arranged, helpFor, resting, roughly, said, standing, usedUp } from './accounts'
import { Brand } from './brands'
import { why } from './inventory'
import { chosenIn } from './lasting'
import type { LayoutState } from './layout'
import { limitedUntil, soloWriters, stateForMore, usesOf, workerName } from './model'
import type { Account, Asked, Model, Snapshot, Way, Worker } from './types'
import { commanded, Mark, openDialog, usePressOutside } from './ui'
import type { App } from './useSpool'

/** A model of an account, and one way to ask for it. `gone` is the older one that it stands in for. */
type Choice = {a:Account; m:Model; way:Way; gone?:string}
/** What a person chose, with the name it had then. */
type Kept = Way & {name:string}
const same=(x:Asked,y:Asked)=>x.worker===y.worker&&JSON.stringify(x.pick)===JSON.stringify(y.pick)
const like=(x:Way,y:Way)=>x.effort===y.effort&&!x.fast===!y.fast
const family=(name:string)=>name.replace(/[\d.]+/g,'').replace(/\W+/g,' ').trim()
/** What was chosen earlier. A model that its tool has no more goes to the newest of its family. */
export function find(s:Snapshot|null,old:Kept):Choice[]{
  const all=(s?.accounts??[]).flatMap(a=>(a.models??[]).map(m=>({a,m})))
  for(const {a,m} of all){const way=m.ways.find(way=>same(way,old));if(way)return [{a,m,way}]}
  return all.filter(({a,m})=>a.workers.includes(old.worker)&&family(m.name)===family(old.name)).slice(0,1).map(({a,m})=>
    ({a,m,way:m.ways.find(way=>like(way,old))??m.ways.find(way=>way.usual)??m.ways[0],gone:m.name===old.name?undefined:old.name}))
}
/** How hard it thinks and whether it hurries: "medium, fast". */
export const manner=(way:{effort?:string|null;fast?:boolean})=>[way.effort,way.fast&&'fast'].filter(Boolean).join(', ')
/** Who answers, with the mark of who made it. */
export function Who({mark,name,way,size}:{mark?:string|null;name:string;way:{effort?:string|null;fast?:boolean};size:number}){
  return <><Brand id={mark??'local'} size={size}/><b>{name}</b>{manner(way)&&<span>{manner(way)}</span>}</>
}

const works=['Ready','Busy','Not checked','No reading','Unknown','Unverified']
/** An agent as the leader finds it. It has a place beside the jobs, and one that gets no jobs still answers. */
const leading=(w:Worker):Worker=>({...w,off:false,blocked:w.leader_blocked??null})
/** Why a model cannot answer now, and when it can. Nothing, if it can. */
export function obstacle(s:Snapshot,{a,m,way:{worker}}:Choice,now:number){
  const w=s.workers[worker]&&leading(s.workers[worker])
  // The limit of another model does not count.
  const out=a.limits.filter(l=>l.state==='used_up'&&(l.id===m.window||(l.only_for?.includes(worker)??!a.models!.some(x=>x.window===l.id))))
  if(out.length)return usedUp(Math.max(...out.map(l=>l.resets_at??0)),now)
  return w?hindrance(s,worker,w,works,now):'turned off'
}
function hindrance(s:Snapshot,id:string,w:Worker,able:string[],now:number){
  const state=stateForMore(s,w)
  if(state==='Limited')return usedUp(limitedUntil(s,w),now)
  return able.includes(state)?'':state==='Needs sign-in'?'signed out':why(s,id,w,state)[0]??state.toLowerCase()
}
/** Whom Auto would ask now, in this order, why it passes over the others, and who of them is
 * back first. The engine decides it the same way, once it has read the limits and checked the
 * sign-ins again. */
export function order(s:Snapshot,leaders:string[],now:number){
  const all=leaders.map(id=>{const w=leading(s.workers[id]);return {name:usesOf(id)?.name??workerName(id),
    why:hindrance(s,id,w,['Ready','Not checked','Unknown','Unverified'],now),until:limitedUntil(s,w)??0}})
  const passed=all.filter(x=>x.why),[first]=passed.filter(x=>x.until>now).sort((x,y)=>x.until-y.until)
  return {next:[...new Set(all.filter(x=>!x.why).map(x=>x.name))],passed,back:first?first.name+' is back in '+roughly(first.until-now)+'.':''}
}

/** Whom this person asks in this factory: Spool picks, or it is the last of their own choices.
 * `gone` is what they chose, if its tool has it no more. */
export function useAsked(app:App){
  const of=app.session!,key='asked:'+of.file
  const [kept,setKept]=useState<{auto:boolean;last:Kept[]}>(()=>{
    try{return {auto:true,last:[],...JSON.parse(chosenIn('asked',of)??'{}')}}catch{return {auto:true,last:[]}}
  })
  // Where nothing took the place of what is gone, Spool picks again.
  const last=kept.last.flatMap(old=>find(app.snapshot,old)).filter((x,n,all)=>all.findIndex(y=>y.m===x.m)===n),now=kept.auto?undefined:find(app.snapshot,kept.last[0])[0]
  function choose(to?:Choice){
    const all=to?[to,...last.filter(old=>old.m!==to.m)].slice(0,3).map(({m,way})=>({...way,name:m.name})):kept.last
    setKept({auto:!to,last:all})
    try{localStorage.setItem(key,JSON.stringify({auto:!to,last:all}))}catch{/* Private storage can be full or disabled. */}
  }
  return {now,last,gone:now?now.gone:kept.auto||!app.snapshot?undefined:kept.last[0]?.name,choose}
}

/** `ways` are those that can be asked now, and `way` is the one this row stands for. */
type Row = {id:string; name:string; note?:string; dim?:boolean; mine?:boolean; mark?:string; a?:Account; m?:Model; ways?:Way[]; way?:Way; run?:()=>void}
type Group = {name:string; a?:Account; rows:Row[]}

/** Every account with what is left of it, its models and how hard each can think. */
export function Picker({app,state,asked,near,close}:{app:App;state:LayoutState;asked:ReturnType<typeof useAsked>;near:HTMLElement;close:()=>void}){
  const s=app.snapshot!,{now}=app,{used}=state.layout.pool
  const [query,setQuery]=useState(''),[at,setAt]=useState<{id:string;way?:Way;turned:boolean}>(),[wide,setWide]=useState('')
  const box=useRef<HTMLDialogElement>(null)
  const reveal=()=>box.current!.querySelector('[aria-selected=true],.picks>p')?.scrollIntoView({block:'nearest'})
  useLayoutEffect(()=>{
    const dialog=box.current!,shut=openDialog(dialog)
    const place=()=>{
      const {left,top}=near.getBoundingClientRect()
      // When the bottom panel stacks, the button can scroll below the window.
      const edge=Math.min(top,innerHeight)
      Object.assign(dialog.style,{left:Math.max(8,Math.min(left-8,innerWidth-8-dialog.offsetWidth))+'px',bottom:innerHeight-edge+8+'px',maxHeight:edge-20+'px'})
    }
    place()
    // A narrower window moves the button. A shorter list can hide what Enter would choose.
    const watch=new ResizeObserver(()=>{place();reveal()})
    watch.observe(document.documentElement)
    return()=>{watch.disconnect();shut()}
  },[near])
  // The tools say in a live check what models they have, so a new one is here soon after it is out.
  useEffect(()=>{if(app.checked()<Date.now()/1000-600)void app.pull(true,false)},[])

  const words=query.toLowerCase().split(/\s+/).filter(Boolean),{next}=order(s,app.leaders,now),leads=new Set(soloWriters(s))
  /** A row for a model, or none if it is not what was typed. "opus max" finds the model and the effort. */
  function row(a:Account,m:Model,first?:Way,last=false):Row[]{
    const free=m.ways.filter(way=>leads.has(way.worker)&&!obstacle(s,{a,m,way},now)),ways=free.length?free:m.ways
    const text=[a.name,a.maker,a.tool,m.name,...m.ways.map(way=>way.worker)].join(' ').toLowerCase()
    const hits=(way:Way)=>{
      const own=[way.effort,way.pick?.effort,way.fast&&'fast'].filter(Boolean).join(' ')
      return words.every(w=>text.includes(w)||own.includes(w))?words.filter(w=>own.includes(w)).length+words.filter(w=>own.startsWith(w)).length:-1
    }
    // "astra fast" says nothing about the effort, so that stays the usual one.
    const usual=ways.find(way=>way===first)??ways.find(way=>way.usual)??ways[0],near=(way:Way)=>Number(way===usual)+Number(way.effort===usual.effort)
    const way=ways.filter(way=>hits(way)>=0).sort((x,y)=>hits(y)-hits(x)||near(y)-near(x))[0] as Way|undefined
    const note=free.length?undefined:obstacle(s,{a,m,way:ways[0]},now)
    // A row that explains a limit is a different action from choosing that model.
    const id=encodeURIComponent(JSON.stringify([last?'last':free.length?'model':'help',a.id,m.name]))
    return !way||!free.length&&!note?[]:[{id,name:m.name,a,m,ways:free,way,note,dim:!free.length,mine:asked.now?.m===m,run:free.length?undefined:()=>app.open({type:'agent',id:way.worker})}]
  }
  const groups:Group[]=[],out:Row[]=[]
  if(words.every(w=>'auto spool'.includes(w)))groups.push({name:'',rows:[{id:'auto',name:'Auto',note:next[0]?'Next eligible: '+next[0]:'Nobody in your order can answer now',mine:!asked.now}]})
  if(!words.length&&asked.last.length){
    const last=asked.last.flatMap(({a,m,way})=>row(a,m,way,true)).filter(r=>!r.dim)
    groups.push({name:'Last used',rows:last.map(r=>({...r,mark:r.m!.mark??'local',
      name:last.some(x=>x!==r&&x.name===r.name)?r.a!.name+' · '+r.name:r.name}))})
  }
  for(const a of arranged(app,state).rows){
    const rows=(a.models??[]).flatMap(m=>row(a,m,asked.last.find(old=>old.m===m)?.way)).sort((x,y)=>Number(!!x.dim)-Number(!!y.dim)),more=rows.length-4
    if(!rows.length)continue
    // One that cannot answer at all is a single line at the end, which leads to what helps.
    if(rows[0].dim)out.push({...rows[0],id:a.id,name:a.name,mark:a.mark??'local',note:resting(a)?standing(a,now,used):rows[0].note,run:helpFor(a)?()=>helpFor(a)![2](app,a):rows[0].run})
    else groups.push({name:a.name,a,rows:words.length||wide===a.id||more<2?rows:[...rows.slice(0,4),{id:a.id+'-more',name:more+' more models',dim:true,run:()=>{setWide(a.id);go(rows[4])}}]})
  }
  if(out.length)groups.push({name:'Cannot answer now',rows:out})

  // A check can finish just before Enter. Keep the same account and way, even for the first search hit.
  const all=groups.flatMap(g=>g.rows),match=at?all.find(r=>r.id===at.id):words.length?all[0]:all.find(r=>r.mine)??all[0]
  const old=at?.way,current=old?match?.ways?.find(way=>same(way,old)&&like(way,old)):match?.way
  const here=old&&!current?undefined:match,lost=at&&!here?'The list changed. Choose again.':''
  const wayOf=(r:Row)=>r===here?current:r.way
  const go=(r:Row,turned?:Way)=>setAt({id:r.id,way:r.dim?undefined:turned??r.way,turned:!!turned})
  function take(r:Row,way=wayOf(r)){
    if(r.id.endsWith('-more'))return r.run!()
    close()
    if(r.run)r.run();else asked.choose(r.a&&{a:r.a,m:r.m!,way:way!})
  }
  useLayoutEffect(()=>{
    if(!at&&here)go(here)
    reveal()
  },[here?.id,query])
  function keys(e:KeyboardEvent){
    if(e.nativeEvent.isComposing)return
    const down=e.key==='ArrowDown'?1:e.key==='ArrowUp'?-1:0,right=e.key==='ArrowRight'?1:e.key==='ArrowLeft'?-1:0
    if(e.key==='Enter'){e.preventDefault();if(here)take(here)}
    if(down&&all.length){
      e.preventDefault()
      const i=here?all.indexOf(here):down>0?-1:0
      go(all[(i+down+all.length)%all.length])
    }
    if(right&&here?.ways&&here.ways.length>1){e.preventDefault();go(here,here.ways[here.ways.indexOf(current!)+right]??current)}
  }
  const label=(r:Row)=>[r.name,r.way&&!r.dim&&manner(wayOf(r)!),r.note,r.mine&&'chosen'].filter(Boolean).join(', ')
  return <dialog ref={box} className="picker" aria-label="Who answers" onKeyDown={e=>{e.stopPropagation();if(commanded(e)&&e.key==='j'){e.preventDefault();close()}}}
    {...usePressOutside(close)} onCancel={e=>{e.preventDefault();close()}}>
    <label className="pickFind"><Search size={15}/><input type="search" data-focus placeholder="Find a model or an account" aria-label="Find a model or an account" value={query}
      role="combobox" aria-expanded aria-controls="picks" aria-activedescendant={here&&'pick-'+here.id} onKeyDown={keys} onChange={e=>{setQuery(e.target.value);setAt(undefined)}}/></label>
    <div className="picks" id="picks" role="listbox" aria-label="Who can answer">{lost&&<p aria-hidden="true">{lost}</p>}
    {groups.map(g=><div role="group" aria-label={g.a?g.name+', '+standing(g.a,now,used):g.name||'Spool'} key={g.a?.id??g.name}>
      {g.name&&<header>{g.a?<><Brand id={g.a.mark??'local'} size={20}/><b>{g.name}</b><small>{standing(g.a,now,used)}</small></>:<span>{g.name}</span>}</header>}
      {g.rows.map(r=>{
        const way=wayOf(r),many=!r.dim&&(r.ways?.length??0)>1,own=!r.dim&&r.a?.limits.find(l=>l.id===r.m!.window)
        return <div role="option" id={'pick-'+r.id} key={r.id} aria-selected={r===here} aria-label={label(r)} className={'pick'+(r===here?' on':'')+(r.dim?' dim':'')} onClick={()=>take(r)}>
          {r.id==='auto'?<Mark size={20}/>:r.mark&&<Brand id={r.mark} size={20}/>}
          <span>{r.name}{r.id==='auto'?<small>{r.note}</small>:own&&<small>{said(own,used)}</small>}</span>
          {r.dim?<small>{r.note}</small>:way&&(many?r!==here&&<button type="button" tabIndex={-1} onClick={e=>{e.stopPropagation();go(r)}}>{manner(way)}</button>:<small>{manner(way)}</small>)}
          <i>{r.mine?<Check size={15}/>:many&&r!==here&&<ChevronDown size={13}/>}</i>
          {many&&r===here&&<Turn ways={r.ways!} way={way!} take={way=>take(r,way)} turn={way=>{go(r,way);asked.choose({a:r.a!,m:r.m!,way})}}/>}
        </div>})}
    </div>)}
      {!lost&&!all.length&&<p>Nothing is called that. Try a model, an account or an effort, such as “opus max”.</p>}
    </div>
    <span className="mdSaid" role="status">{lost||at?.turned&&current&&manner(current)}</span>
    <footer aria-hidden="true"><span><kbd>↑</kbd><kbd>↓</kbd>model</span><span><kbd>←</kbd><kbd>→</kbd>effort</span><span><kbd>↵</kbd>choose</span></footer>
  </dialog>
}

/** How hard a model thinks, and whether it hurries. An effort is the last word of a choice. Fast mode goes with each of them. */
function Turn({ways,way,take,turn}:{ways:Way[];way:Way;take:(way:Way)=>void;turn:(way:Way)=>void}){
  const efforts=[...new Set(ways.map(x=>x.effort))].filter(Boolean),other=ways.find(x=>x.effort===way.effort&&!x.fast===!!way.fast)
  const to=(effort?:string)=>ways.find(x=>x.effort===effort&&!x.fast===!way.fast)??ways.find(x=>x.effort===effort)!
  return <div className="turnTo" onClick={e=>e.stopPropagation()}>
    {efforts.length>1&&efforts.map(effort=><button type="button" tabIndex={-1} key={effort} className={effort===way.effort?'at':undefined} onClick={()=>take(to(effort))}>{effort}</button>)}
    {(other||way.fast)&&<button type="button" tabIndex={-1} className={'quick'+(way.fast?' at':'')} disabled={!other} onClick={()=>turn(other!)}>fast</button>}
    <p>{way.fast||efforts.length<2?'Fast mode answers sooner':'More effort takes longer'} and uses more of what is left.</p>
  </div>
}
