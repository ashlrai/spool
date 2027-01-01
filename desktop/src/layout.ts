import { useCallback, useEffect, useState } from 'react'
import type { Page } from './types'

// How this computer shows Spool. Nothing here reaches the pool, its access
// settings or a worker, so a bad value can only ever fall back to a default.
export const places={home:'Home',live:'Live',work:'Work',resources:'Resources',insights:'Insights'} as const
export type Place=keyof typeof places
/** A place with more than one page shows them as tabs. The first is where it opens. */
export const pagesOf:Record<Place,Page[]>={
  home:['overview'],live:['live'],work:['queue','changes'],
  resources:['agents','usage','compute','integrations','routes','memory','network'],
  insights:['analytics','spend','improve'],
}
const placeIds=Object.keys(places) as Place[]
export const placeOf=(page:Page)=>placeIds.find(id=>pagesOf[id].includes(page))
/** Every page that has a number key, from 1. */
export const numbered:Page[]=['overview','live','queue','agents','usage','changes','analytics','compute','integrations']
// Everything and the command search lead to these. They can be tabs too.
const quiet:Page[]=['routes','memory','network']
export const owners={anthropic:'Anthropic',openai:'OpenAI',google:'Google',xai:'xAI',cognition:'Cognition',zai:'Z.ai',meta:'Meta',other:'Other providers',local:'Local models',computers:'Your computers'} as const
export type Owner=keyof typeof owners
export const panels=['work','allowances','map'] as const
export type Panel=typeof panels[number]
export const panelNames:Record<Panel,string>={work:'Recent work',allowances:'Resource pool',map:'Fleet map'}
export const accents=['indigo','woad','verdigris','cochineal','walnut','graphite'] as const
export type Accent=typeof accents[number]
export type Theme='light'|'dim'|'dark'
/** In percent of the usual size. */
export const textSizes=[[90,'Small'],[100,'Normal'],[115,'Large'],[135,'Very large']] as const
export type TextSize=typeof textSizes[number][0]
export const groupings={kind:'Kind',maker:'Maker',none:'Nothing'} as const
/** Where the leader stands. */
export const sides={left:'Left',right:'Right',bottom:'Bottom',float:'Floating'} as const
export type Side=keyof typeof sides
type Order<T>={order:T[];hidden:T[]}
export type Point=[number,number]
export const orbSizes=[44,48,64] as const
export type Layout={version:2;night:'dim'|'dark';prompts:string[];rail:'open'|'mini'|null;side:Side;leader:number|null;wide:number|null;tall:number|null;low:number|null;spot:Point|null;orb:boolean;orbSpot:Point|null;orbSize:typeof orbSizes[number];accent:Accent;roomy:boolean;
  chatSpot:Point|null;chatSize:Point|null
  pool:Order<string>&{by:keyof typeof groupings;soon:boolean;used:boolean;full:boolean;shut:boolean;closed:string[]}
  nav:Order<Place>;tabs:Order<Page>;overview:Order<Panel>;resources:Order<Owner>&{grid:boolean;map:boolean}}
/** How wide the leader can be, how tall over the page, and how tall at the bottom. */
export const leaderRange=[280,620] as const,tallRange=[360,900] as const,lowRange=[240,700] as const
/** How wide the sidebar can be with its names. Narrower than that it shows only icons. */
export const railRange=[180,360] as const
const within=(n:unknown,[least,most]:readonly[number,number])=>typeof n==='number'&&Number.isFinite(n)?Math.round(Math.min(most,Math.max(least,n))):null
export const starters=['What should run next?','Which limits could block work?','Summarize this factory.']
export const promptLimit=6
const key='spool.layout'

export function arrange<T extends string>(value:unknown,known:readonly T[],keep?:T):Order<T>{
  const v=(value??{}) as Partial<Order<T>>
  const valid=(list:unknown)=>Array.isArray(list)?[...new Set(list)].filter((x):x is T=>known.includes(x as T)):[]
  const order=valid(v.order)
  // Pages added by an update stay reachable in their usual position.
  for(const [i,id] of known.entries())if(!order.includes(id))order.splice(i,0,id)
  return {order,hidden:valid(v.hidden).filter(id=>id!==keep)}
}
// Before there were places, `nav` listed the pages themselves, in this order
// unless the person chose another one. A chosen order moves the places and
// their tabs. What was hidden stays hidden.
const sidebar:Page[]=[...numbered.slice(0,6),'improve',...numbered.slice(6)]
function upgrade(v:Partial<Layout>):Partial<Layout>{
  if(!v.nav||v.tabs)return v
  const old=arrange(v.nav,sidebar,'overview')
  const gone=placeIds.filter(id=>pagesOf[id].every(p=>old.hidden.includes(p)||!sidebar.includes(p)))
  const tabs=placeIds.flatMap(id=>{
    const [was,now]=[sidebar,old.order].map(list=>list.filter(p=>pagesOf[id].includes(p)))
    return was.join()===now.join()?pagesOf[id]:[...now,...pagesOf[id].filter(p=>!now.includes(p))]
  })
  return {...v,nav:{order:[...new Set(old.order.map(p=>placeOf(p)!))],hidden:gone},
    tabs:{order:tabs,hidden:[...quiet,...old.hidden.filter(p=>!gone.includes(placeOf(p)!))]}}
}
const texts=(list:unknown)=>Array.isArray(list)?[...new Set(list)].filter((x):x is string=>typeof x==='string').slice(0,200):[]
const point=(value:Point|null|undefined)=>Array.isArray(value)&&value.length===2&&value.every(Number.isFinite)?value:null
export function clean(value:unknown):Layout{
  const v=upgrade((value&&typeof value==='object'?value:{}) as Partial<Layout>)
  const prompts=Array.isArray(v.prompts)?v.prompts.filter(x=>typeof x==='string').map(x=>x.slice(0,200)).slice(0,promptLimit):starters
  // Results come before the map now. Who never chose an order gets the new one.
  const overview=v.version!==2&&String(v.overview?.order)==='map,allowances,work'?{...v.overview,order:[...panels]}:v.overview
  return {
    version:2,night:v.night==='dark'?'dark':'dim',prompts,rail:v.rail==='open'||v.rail==='mini'?v.rail:null,side:Object.hasOwn(sides,String(v.side))?v.side!:'right',
    leader:within(v.leader,leaderRange),tall:within(v.tall,tallRange),low:within(v.low,lowRange),spot:point(v.spot),wide:within(v.wide,railRange),
    orb:v.orb===true,orbSpot:point(v.orbSpot),orbSize:orbSizes.find(n=>n===v.orbSize)??48,
    chatSpot:point(v.chatSpot),chatSize:point(v.chatSize),
    accent:accents.includes(v.accent as Accent)?v.accent as Accent:'indigo',roomy:v.roomy!==false,
    // Another pool has other accounts, so what this one does not know stays.
    pool:{order:texts(v.pool?.order),hidden:texts(v.pool?.hidden),by:Object.hasOwn(groupings,String(v.pool?.by))?v.pool!.by:'kind',soon:v.pool?.soon===true,used:v.pool?.used===true,
      full:v.pool?.full===true,shut:v.pool?.shut===true,closed:texts(v.pool?.closed)},
    nav:arrange(v.nav,placeIds,'home'),tabs:arrange(v.tabs??{hidden:quiet},placeIds.flatMap(id=>pagesOf[id])),overview:arrange(overview,panels),
    resources:{...arrange(v.resources,Object.keys(owners) as Owner[]),grid:v.resources?.grid===true,map:v.resources?.map===true},
  }
}
export const standard=clean(null)
/** The tabs of a place. A hidden page that is open still shows where you are. */
export function tabsOf({tabs}:Layout,place:Place,open?:Page){
  const own=tabs.order.filter(id=>pagesOf[place].includes(id)),near=!!open&&quiet.includes(open)
  const shown=own.filter(id=>id===open||(near&&quiet.includes(id))||!tabs.hidden.includes(id))
  return shown.length?shown:own.slice(0,1)
}
export function move<T>(list:T[],from:number,to:number){
  if(from===to||from<0||to<0||from>=list.length||to>=list.length)return list
  const next=[...list];next.splice(to,0,...next.splice(from,1));return next
}
/** The rows with this one in the place of another. Rows of one group stay together, so past its edge the whole group moves. */
export function sorted<T>(rows:T[],id:T,over:T,group:(id:T)=>unknown){
  const near=group(id),far=group(over)
  if(near===far)return move(rows,rows.indexOf(id),rows.indexOf(over))
  const groups=[...new Set(rows.map(group))]
  return move(groups,groups.indexOf(near),groups.indexOf(far)).flatMap(g=>rows.filter(x=>group(x)===g))
}
function read(){try{return clean(JSON.parse(localStorage.getItem(key)??'null'))}catch{return standard}}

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
