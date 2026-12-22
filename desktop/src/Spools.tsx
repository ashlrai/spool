import { Fragment, useId, type ReactNode } from 'react'
import { brandKey } from './brands'
import { absolute, elapsed, meterName, percent, readingNote, sortedWindows, until, usedPercent } from './model'
import type { Snapshot } from './types'
import { ResourceName } from './ui'
import './spools.css'

type Row=[string,Snapshot['windows'][string]]

// Thread thickness is the reading. A full spool reaches the flange, an empty
// one shows its bare core and a missing reading is never drawn as zero.
export function SpoolGauge({left}:{left:number|null}){
  const share=left===null?0:Math.min(100,Math.max(0,left))/100
  const half=share?7.5+share*15.5:0
  return <svg className={'spoolGauge'+(left===null?' unread':'')} viewBox="0 0 60 66" aria-hidden="true" focusable="false">
    <rect className="spoolCore" x="24" y="9" width="12" height="48"/>
    {half>0&&<g className="spoolThread">{Array.from({length:7},(_,i)=>
      <rect key={i} x={30-half} width={half*2} y={12.4+i*6.1} height="5" rx="2.5" transform={`rotate(-5 30 ${14.9+i*6.1})`}/>)}</g>}
    <rect className="spoolFlange" x="3" y="2" width="54" height="7.5" rx="3.75"/>
    <rect className="spoolFlange" x="3" y="56.5" width="54" height="7.5" rx="3.75"/>
  </svg>
}

// The drawing of brand/spool-wordmark.svg. The thread moves along itself
// only while agents work.
const FRONT='M242 63A39 39 0 1 0 274.36 123.77L303.64 80.23A39 39 0 1 1 336 141'
export function Wordmark({height=27,working=false}:{height?:number;working?:boolean}){
  const mask=useId()
  return <svg className={'wordmark'+(working?' working':'')} viewBox="0 0 427 204" height={height} role="img" aria-label="Spool">
    <path strokeWidth="24" d="M49.58 74.2A19.5 19.5 0 1 0 25.48 100.05L37.52 103.95A19.5 19.5 0 1 1 13.42 129.8"/>
    <circle cx="127" cy="102" r="39"/>
    <path d="M88 53V204M414 9V151"/>
    <mask id={mask} maskUnits="userSpaceOnUse" x="0" y="0" width="999" height="999">
      <path fill="#fff" stroke="none" d="M0 0h999v999H0Z"/><path stroke="#000" strokeWidth="35" d={FRONT}/></mask>
    <g className="threadBack" mask={`url(#${mask})`}><path d="M242 63A39 39 0 0 1 274.36 80.23L303.64 123.77A39 39 0 0 0 336 141"/>
      {working&&<path className="run" d="M336 141A39 39 0 0 1 303.64 123.77L274.36 80.23A39 39 0 0 0 242 63"/>}</g>
    <path className="threadFront" d={FRONT}/>
    {working&&<path className="run front" d={FRONT}/>}
  </svg>
}

function label(id:string){
  const [owner,...rest]=meterName(id).split(' · ')
  return {owner,window:rest.join(' · ').replace(/^./,s=>s.toUpperCase())}
}

export function SpoolRack({s,now,fallback=null}:{s:Snapshot;now:number;fallback?:ReactNode}){
  const read:Row[]=[],unread:Row[]=[]
  for(const row of sortedWindows(s,now))(usedPercent(row[1],now)===null?unread:read).push(row)
  if(!read.length)return fallback
  const shelves=new Map<string,Row[]>()
  for(const row of read){
    const key=brandKey(row[0])??label(row[0]).owner
    shelves.set(key,[...(shelves.get(key)??[]),row])
  }
  return <div className="rack">
    <ul className="shelves" aria-label="Allowance left by provider">{[...shelves].map(([key,rows])=>
      <li key={key} className="shelf" data-thread={key}>
        <ul>{rows.map(([id,r])=>{
          const left=100-usedPercent(r,now)!
          const end=r.reset_at??r.expires_at
          const {owner,window}=label(id)
          return <li key={id} title={r.observed_at?'Read '+elapsed(r.observed_at,now):readingNote(r,now)}>
            <SpoolGauge left={left}/>
            <strong className={left<=10?'warn':''}>{percent(left)}<span> left</span></strong>
            <b>{rows.length>1||window?window||owner:owner}</b>
            <small title={absolute(end)}>{end==null?'No reset date':r.reset_at?'Resets in '+until(end,now):'Ends in '+until(end,now)}</small>
          </li>
        })}</ul>
        <h3><ResourceName id={rows[0][0]}>{label(rows[0][0]).owner}</ResourceName></h3>
      </li>)}</ul>
    {unread.length>0&&<p className="unreadNote"><SpoolGauge left={null}/><span><b>No current reading</b> for {unread.map(([id],i)=>
      <Fragment key={id}>{i>0&&', '}<span title={readingNote(s.windows[id],now)}>{meterName(id).replace(' · ',' ')}</span></Fragment>)}</span></p>}
  </div>
}
