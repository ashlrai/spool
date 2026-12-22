import { useEffect, useRef, useState } from 'react'
import { ArrowDown, ArrowUp, Eye, EyeOff, GripVertical, PanelLeft, PanelRight, Plus, Trash2, X } from 'lucide-react'
import { accents, move, owners, pagesOf, panelNames, places, promptLimit, type Accent, type LayoutState, type Owner, type Panel, type Place, type Theme } from './layout'
import { views } from './model'
import type { Page } from './types'
import { IconButton } from './ui'
import type { App } from './useSpool'
import './customize.css'

const dyes:Record<Accent,string>={indigo:'Indigo',woad:'Woad blue',verdigris:'Verdigris',cochineal:'Cochineal',walnut:'Walnut',graphite:'Graphite'}
const themes:[Theme,string][]=[['light','Light'],['dim','Dim'],['dark','Dark']]

function Arrange<T extends string>({title,items,hidden,names,fixed,onChange}:{title:string;items:T[];hidden:T[];names:Record<T,string>;fixed?:T;
  onChange:(value:{order:T[];hidden:T[]})=>void}){
  const [drag,setDrag]=useState<number|null>(null)
  const place=(from:number,to:number)=>onChange({order:move(items,from,to),hidden})
  return <section><h3>{title}</h3><ul className="arrange">{items.map((id,i)=>{
    const off=hidden.includes(id)
    return <li key={id} className={(off?'off':'')+(drag===i?' dragging':'')} draggable
      onDragStart={e=>{setDrag(i);e.dataTransfer.effectAllowed='move';e.dataTransfer.setData('text/plain',id)}}
      onDragOver={e=>{if(drag===null)return;e.preventDefault();if(drag!==i){place(drag,i);setDrag(i)}}}
      onDrop={e=>e.preventDefault()} onDragEnd={()=>setDrag(null)}>
      <GripVertical size={14} aria-hidden/><span>{names[id]}</span>
      <IconButton icon={ArrowUp} text={'Move '+names[id]+' up'} disabled={i===0} run={()=>place(i,i-1)}/>
      <IconButton icon={ArrowDown} text={'Move '+names[id]+' down'} disabled={i===items.length-1} run={()=>place(i,i+1)}/>
      <IconButton icon={off?EyeOff:Eye} text={(off?'Show ':'Hide ')+names[id]} disabled={id===fixed}
        run={()=>onChange({order:items,hidden:off?hidden.filter(x=>x!==id):[...hidden,id]})}/>
    </li>})}</ul></section>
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
        <div className="segmented" role="group" aria-label="Spacing">
          <button aria-pressed={layout.roomy} onClick={()=>change({roomy:true})}>Roomy</button>
          <button aria-pressed={!layout.roomy} onClick={()=>change({roomy:false})}>Compact</button></div>
      </section>
      <section><h3>Window</h3>
        <div className="choice"><span>Sidebar</span><div className="segmented" role="group" aria-label="Sidebar">
          <button aria-pressed={!mini} onClick={()=>change({rail:'open'})}>Names</button>
          <button aria-pressed={mini} onClick={()=>change({rail:'mini'})}>Icons</button></div></div>
        <div className="choice"><span>Leader</span><div className="segmented" role="group" aria-label="Leader position">
          <button aria-pressed={layout.side==='left'} onClick={()=>change({side:'left'})}><PanelLeft size={14}/>Left</button>
          <button aria-pressed={layout.side==='right'} onClick={()=>change({side:'right'})}><PanelRight size={14}/>Right</button></div></div>
      </section>
      <section><h3>Quick prompts</h3>
        <div className="promptList">{layout.prompts.map((text,i)=><div key={i}>
          <input value={text} autoFocus={!text} maxLength={200} aria-label={'Quick prompt '+(i+1)} placeholder="Ask the leader…" onChange={e=>change({prompts:layout.prompts.map((x,n)=>n===i?e.target.value:x)})}/>
          <IconButton icon={Trash2} text={'Remove prompt '+(i+1)} run={()=>change({prompts:layout.prompts.filter((_,n)=>n!==i)})}/></div>)}</div>
        {layout.prompts.length<promptLimit&&<button className="btn" onClick={()=>change({prompts:[...layout.prompts,'']})}><Plus size={14}/>Add prompt</button>}
      </section>
      <Arrange<Place> title="Places in the sidebar" items={layout.nav.order} hidden={layout.nav.hidden} names={places} fixed="home" onChange={nav=>change({nav})}/>
      <Arrange<Panel> title="Panels on Home" items={layout.overview.order} hidden={layout.overview.hidden} names={panelNames} onChange={overview=>change({overview})}/>
      {layout.nav.order.filter(id=>pagesOf[id].length>1).map(id=>
        <Arrange<Page> key={id} title={'Tabs in '+places[id]} items={layout.tabs.order.filter(p=>pagesOf[id].includes(p))} hidden={layout.tabs.hidden} names={views}
          onChange={({order,hidden})=>change({tabs:{order:[...layout.tabs.order.filter(p=>!order.includes(p)),...order],hidden}})}/>)}
      <Arrange<Owner> title="Providers in Everything" items={layout.resources.order} hidden={layout.resources.hidden} names={owners} onChange={v=>change({resources:{...layout.resources,...v}})}/>
    </div>
    <footer><span>Saved on this computer</span><button className="link" onClick={state.reset}>Reset layout</button></footer>
  </aside>
}
