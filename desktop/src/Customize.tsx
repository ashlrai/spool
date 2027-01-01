import { useEffect, useRef, useState, type DragEvent } from 'react'
import { ArrowDown, ArrowUp, Eye, EyeOff, GripVertical, Plus, Trash2, X } from 'lucide-react'
import { arranged } from './accounts'
import { accents, groupings, orbSizes, owners, pagesOf, panelNames, places, promptLimit, sorted, textSizes, type Accent, type LayoutState, type Owner, type Panel, type Place, type Theme } from './layout'
import { Sides } from './LeaderPlace'
import { LeaderProfile } from './LeaderProfile'
import { ReportedFacts } from './ReportedFacts'
import { views } from './model'
import { Slide } from './motion'
import type { Page } from './types'
import { IconButton } from './ui'
import type { App } from './useSpool'
import './customize.css'

const dyes:Record<Accent,string>={indigo:'Indigo',woad:'Woad blue',verdigris:'Verdigris',cochineal:'Cochineal',walnut:'Walnut',graphite:'Graphite'}
const themes:[Theme,string][]=[['light','Light'],['dim','Dim'],['dark','Dark']]

/** Rows that a person drags into another order. Those of one group stay together. */
export function useSort<T extends string>(items:T[],order:(items:T[])=>void,group:(id:T)=>unknown=()=>0){
  const [drag,setDrag]=useState<T|null>(null)
  const place=(id:T,over:T)=>order(sorted(items,id,over,group))
  const row=(id:T)=>({draggable:true,
    onDragStart:(e:DragEvent)=>{setDrag(id);e.dataTransfer.effectAllowed='move';e.dataTransfer.setData('text/plain',id)},
    onDragOver:(e:DragEvent)=>{
      if(drag===null)return
      e.preventDefault()
      // A row, or a whole group, gives way at its middle, so nothing jumps back.
      const near=group(id)===group(drag)?[id]:items.filter(x=>group(x)===group(id)),{top,height}=e.currentTarget.getBoundingClientRect()
      const past=(near.indexOf(id)+(e.clientY-top)/height)/near.length-.5
      if(items.indexOf(drag)<items.indexOf(id)?past>=0:past<=0)if(drag!==id)place(drag,id)
    },
    onDrop:(e:DragEvent)=>e.preventDefault(),onDragEnd:()=>setDrag(null)})
  return {drag,row,place}
}
function Arrange<T extends string>({title,items,hidden,names,fixed,group,onChange}:{title:string;items:T[];hidden:T[];names:Record<T,string>;fixed?:T;
  group?:(id:T)=>unknown;onChange:(value:{order:T[];hidden:T[]})=>void}){
  const {drag,row,place}=useSort(items,order=>onChange({order,hidden}),group)
  return <section><h3>{title}</h3><Slide as="ul" className="arrange">{items.map((id,i)=>{
    const off=hidden.includes(id)
    return <li key={id} className={(off?'off':'')+(drag===id?' dragging':'')} {...row(id)}>
      <GripVertical size={14} aria-hidden/><span>{names[id]}</span>
      <IconButton icon={ArrowUp} text={'Move '+names[id]+' up'} disabled={i===0} run={()=>place(id,items[i-1])}/>
      <IconButton icon={ArrowDown} text={'Move '+names[id]+' down'} disabled={i===items.length-1} run={()=>place(id,items[i+1])}/>
      <IconButton icon={off?EyeOff:Eye} text={(off?'Show ':'Hide ')+names[id]} disabled={id===fixed}
        run={()=>onChange({order:items,hidden:off?hidden.filter(x=>x!==id):[...hidden,id]})}/>
    </li>})}</Slide></section>
}

function Choice<T extends string>({name,options,value,run}:{name:string;options:Record<T,string>;value:T;run:(value:T)=>void}){
  return <div className="choice"><span>{name}</span><div className="segmented" role="group" aria-label={name}>
    {(Object.keys(options) as T[]).map(id=><button key={id} aria-pressed={value===id} onClick={()=>run(id)}>{options[id]}</button>)}</div></div>
}
/** For the whole app at once, and each page keeps its order. */
export function TextSizes({app}:{app:App}){
  return <div className="segmented" role="group" aria-label="Text size">{textSizes.map(([size,name])=>
    <button key={size} aria-pressed={app.textSize===size} title={size===100?undefined:'Everything at '+size+'%'} onClick={()=>app.setTextSize(size)}>{name}</button>)}</div>
}
/** How the sidebar shows the resource pool: in its own menu and in Customize. */
export function PoolSettings({app,state}:{app:App;state:LayoutState}){
  const {pool}=state.layout,{rows,ids,groupOf,set}=arranged(app,state)
  return <><section><h3>Resource pool</h3>
    <Choice name="Shows" options={{full:'All limits',line:'One line',shut:'Closed'}} value={pool.shut?'shut':pool.full?'full':'line'} run={v=>set({shut:v==='shut',...v!=='shut'&&{full:v==='full'}})}/>
    <Choice name="Groups" options={groupings} value={pool.by} run={by=>set({by})}/>
    <Choice name="Order" options={{own:'As below',soon:'Ends first'}} value={pool.soon?'soon':'own'} run={v=>set({soon:v==='soon'})}/>
    <Choice name="Percent" options={{left:'Left',used:'Used'}} value={pool.used?'used':'left'} run={v=>set({used:v==='used'})}/></section>
    {rows.length>0&&<Arrange title="Accounts in the pool" items={ids} hidden={pool.hidden} names={Object.fromEntries(rows.map(a=>[a.id,a.name]))}
      group={groupOf} onChange={set}/>}</>
}

export function Customize({app,state,close}:{app:App;state:LayoutState;close:()=>void}){
  const {layout,change,mini}=state
  const panel=useRef<HTMLElement>(null)
  useEffect(()=>{panel.current?.focus()},[])
  return <aside className="customize" ref={panel} tabIndex={-1} aria-label="Customize Spool" onKeyDown={e=>{if(e.key==='Escape'){e.stopPropagation();close()}}}>
    <header><h2>Customize</h2><IconButton icon={X} text="Close customize" run={close}/></header>
    <div className="customizeBody">
      <section><h3>Appearance</h3>
        <div className="segmented" role="group" aria-label="Theme">{themes.map(([id,name])=>
          <button key={id} aria-pressed={app.theme===id} onClick={()=>{app.setTheme(id);if(id!=='light')change({night:id})}}>{name}</button>)}</div>
        <div className="dyes" role="group" aria-label="Accent color">{accents.map(id=>
          <button key={id} data-dye={id} aria-pressed={layout.accent===id} aria-label={dyes[id]} title={dyes[id]} onClick={()=>change({accent:id})}/>)}
          <span>{dyes[layout.accent]}</span></div>
        <TextSizes app={app}/>
        <div className="segmented" role="group" aria-label="Spacing">
          <button aria-pressed={layout.roomy} onClick={()=>change({roomy:true})}>Roomy</button>
          <button aria-pressed={!layout.roomy} onClick={()=>change({roomy:false})}>Compact</button></div>
      </section>
      <section><h3>Window</h3>
        <div className="choice"><span>Sidebar</span><div className="segmented" role="group" aria-label="Sidebar">
          <button aria-pressed={!mini} onClick={()=>change({rail:'open'})}>Names</button>
          <button aria-pressed={mini} onClick={()=>change({rail:'mini'})}>Icons</button></div></div>
        <div className="choice"><span>Leader</span></div><Sides state={state}/>
        <div className="choice"><span>Avatar size</span><div className="segmented" role="group" aria-label="Avatar size">
          {orbSizes.map(orbSize=><button key={orbSize} aria-pressed={layout.orbSize===orbSize} onClick={()=>change({orbSize})}>{orbSize} px</button>)}
        </div></div>
      </section>
      <LeaderProfile/>
      <section><h3>Quick prompts</h3>
        <div className="promptList">{layout.prompts.map((text,i)=><div key={i}>
          <input value={text} autoFocus={!text} maxLength={200} aria-label={'Quick prompt '+(i+1)} placeholder="Ask the leader…" onChange={e=>change({prompts:layout.prompts.map((x,n)=>n===i?e.target.value:x)})}/>
          <IconButton icon={Trash2} text={'Remove prompt '+(i+1)} run={()=>change({prompts:layout.prompts.filter((_,n)=>n!==i)})}/></div>)}</div>
        {layout.prompts.length<promptLimit&&<button className="btn" onClick={()=>change({prompts:[...layout.prompts,'']})}><Plus size={14}/>Add prompt</button>}
      </section>
      <Arrange<Place> title="Places in the sidebar" items={layout.nav.order} hidden={layout.nav.hidden} names={places} fixed="home" onChange={nav=>change({nav})}/>
      <PoolSettings app={app} state={state}/>
      <ReportedFacts app={app}/>
      <Arrange<Panel> title="Panels on Home" items={layout.overview.order} hidden={layout.overview.hidden} names={panelNames} onChange={overview=>change({overview})}/>
      {layout.nav.order.filter(id=>pagesOf[id].length>1).map(id=>
        <Arrange<Page> key={id} title={'Tabs in '+places[id]} items={layout.tabs.order.filter(p=>pagesOf[id].includes(p))} hidden={layout.tabs.hidden} names={views}
          onChange={({order,hidden})=>change({tabs:{order:[...layout.tabs.order.filter(p=>!order.includes(p)),...order],hidden}})}/>)}
      <Arrange<Owner> title="Providers in Everything" items={layout.resources.order} hidden={layout.resources.hidden} names={owners} onChange={v=>change({resources:{...layout.resources,...v}})}/>
    </div>
    <footer><span>Saved on this computer</span><button className="link" onClick={state.reset}>Reset layout</button></footer>
  </aside>
}
