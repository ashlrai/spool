import { useCallback, useEffect, useState } from 'react'
import type { Page } from './types'

// How this computer shows Spool. Nothing here reaches the pool, its access
// settings or a worker, so a bad value can only ever fall back to a default.
export const pages:Page[]=['overview','live','queue','agents','usage','changes','improve','analytics','compute','models','integrations','updates','community']
export const panels=['map','allowances','work'] as const
export type Panel=typeof panels[number]
export const panelNames:Record<Panel,string>={map:'Fleet map',allowances:'Resource pool',work:'Recent work'}
export const accents=['indigo','woad','verdigris','cochineal','walnut','graphite'] as const
export type Accent=typeof accents[number]
export type Theme='light'|'dim'|'dark'
type Order<T>={order:T[];hidden:T[]}
export type Layout={night:'dim'|'dark';prompts:string[];rail:'open'|'mini'|null;side:'left'|'right';leader:number|null;accent:Accent;roomy:boolean;nav:Order<Page>;overview:Order<Panel>}
export const leaderRange=[280,620] as const
export const starters=['What should run next?','Which limits could block work?','Summarize this factory.']
export const promptLimit=6
const key='spool.layout'
export const standard:Layout={night:'dim',prompts:starters,rail:null,side:'right',leader:null,accent:'indigo',roomy:true,
  nav:{order:pages,hidden:[]},overview:{order:[...panels],hidden:[]}}

function arrange<T extends string>(value:unknown,known:readonly T[],keep?:T):Order<T>{
  const v=(value??{}) as Partial<Order<T>>
  const valid=(list:unknown)=>Array.isArray(list)?[...new Set(list)].filter((x):x is T=>known.includes(x as T)):[]
  const order=valid(v.order)
  // Pages added by an update stay reachable in their usual position.
  for(const [i,id] of known.entries())if(!order.includes(id))order.splice(i,0,id)
  return {order,hidden:valid(v.hidden).filter(id=>id!==keep)}
}
export function clean(value:unknown):Layout{
  const v=(value&&typeof value==='object'?value:{}) as Partial<Layout>
  const width=typeof v.leader==='number'&&Number.isFinite(v.leader)?v.leader:null
  const prompts=Array.isArray(v.prompts)?v.prompts.filter(x=>typeof x==='string').map(x=>x.slice(0,200)).slice(0,promptLimit):starters
  return {
    night:v.night==='dark'?'dark':'dim',prompts,rail:v.rail==='open'||v.rail==='mini'?v.rail:null,side:v.side==='left'?'left':'right',
    leader:width===null?null:Math.round(Math.min(leaderRange[1],Math.max(leaderRange[0],width))),
    accent:accents.includes(v.accent as Accent)?v.accent as Accent:'indigo',roomy:v.roomy!==false,
    nav:arrange(v.nav,pages,'overview'),overview:arrange(v.overview,panels),
  }
}
export function move<T>(list:T[],from:number,to:number){
  if(from===to||from<0||to<0||from>=list.length||to>=list.length)return list
  const next=[...list];next.splice(to,0,...next.splice(from,1));return next
}
function read(){try{return clean(JSON.parse(localStorage.getItem(key)??'null'))}catch{return clean(null)}}

const wide='(max-width:1200px)',phone='(max-width:680px)'
const screen=()=>matchMedia(phone).matches?'phone':matchMedia(wide).matches?'narrow':'wide'

export function useLayout(){
  const [layout,setLayout]=useState(read)
  const [width,setWidth]=useState(screen)
  useEffect(()=>{
    const queries=[wide,phone].map(q=>matchMedia(q))
    const change=()=>setWidth(screen())
    queries.forEach(q=>q.addEventListener('change',change))
    return()=>queries.forEach(q=>q.removeEventListener('change',change))
  },[])
  useEffect(()=>{
    const root=document.documentElement
    root.dataset.accent=layout.accent;root.dataset.density=layout.roomy?'roomy':'compact'
    try{localStorage.setItem(key,JSON.stringify(layout))}catch{/* Private storage can be full or disabled. */}
  },[layout])
  const change=useCallback((patch:Partial<Layout>)=>setLayout(old=>clean({...old,...patch})),[])
  // Names never fit beside the content on a phone-sized window.
  const mini=width==='phone'||(layout.rail?layout.rail==='mini':width==='narrow')
  return {layout,change,mini,toggleRail:()=>change({rail:mini?'open':'mini'}),reset:()=>setLayout(standard)}
}
export type LayoutState=ReturnType<typeof useLayout>
