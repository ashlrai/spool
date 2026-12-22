import { Fragment, type ReactNode } from 'react'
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

export function Wordmark({height=27}:{height?:number}){
  return <svg className="wordmark" viewBox="8 2 460 206" height={height} role="img" aria-label="Spool">
    <path d="M84 58H42a18.5 18.5 0 0 0-7.6 35.4l34 14.4A17.7 17.7 0 0 1 61 142H19M124 58V196M456 14V142"/>
    <circle cx="166" cy="100" r="42"/>
    <circle className="reelFull" cx="276" cy="100" r="31.5"/><circle className="reel" cx="386" cy="100" r="42"/>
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
