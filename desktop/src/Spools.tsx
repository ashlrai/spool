import { useId } from 'react'
import { brandKey } from './brands'
import { creditDollars, windowContext, observedForecast, forecastPace, uncertainForecast } from './accounts'
import { isCredit, readAt, unread } from './inventory'
import { about, absolute, duration, endOf, lastUsed, meterName, meterParts, percent, readingValid, until } from './model'
import type { Account, Reading, Snapshot } from './types'
import { ResourceName } from './ui'
import './spools.css'

type Row=[string,Reading]

// Thread thickness is the reading. A full spool reaches the flange, an empty
// one shows its bare core, an old reading is pale and a missing one is never
// drawn as zero.
export function SpoolGauge({left,old=false}:{left:number|null;old?:boolean}){
  const share=left===null?0:Math.min(100,Math.max(0,left))/100
  const half=share?7.5+share*15.5:0
  return <svg className={'spoolGauge'+(left===null?' unread':old?' old':'')} viewBox="0 0 60 66" aria-hidden="true" focusable="false">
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
  const [owner,...rest]=meterParts(id)
  return {owner,window:rest.join(' ').replace(/^./,s=>s.toUpperCase())}
}

const hour=3600
/** How long an allowance runs, or 0 where nothing tells. Setup gives each length one name. */
function lengthOf(id:string,r:Reading,s:Snapshot,now:number){
  if(/-(short|session)$/.test(id))return 5*hour
  if(id.endsWith('-day'))return 24*hour
  if(id==='fable'||/-(week|secondary)$/.test(id))return 168*hour
  // Codex calls its only limit primary too. Only a week ends this late.
  if(id==='codex-primary')return r.reset_at!-now>5*hour?168*hour:s.windows['codex-secondary']?5*hour:0
  return r.kind==='periodic'?r.seconds!:0
}
/** When it is used up at its average pace so far: never before it starts over is Infinity,
    and null is too early to tell. */
function pace(r:Reading,length:number,used:number,now:number){
  const at=r.observed_at??now,past=length-(r.reset_at!-at)
  if(used>=100||past<length/20||past>length)return null
  const gone=at+(100-used)*past/used
  return {past,gone:gone<r.reset_at!?gone:Infinity}
}

/** Amount and percentage must describe the same uniquely identified limit in this snapshot. */
function rackDollars(s:Snapshot,id:string,r:Reading,left:number,now:number){
  const limits=(s.accounts??[]).flatMap(a=>a.limits.filter(l=>l.id===id))
  const target=id==='anthropic-grant'||id==='duet-week'||id==='duet-day'
  if(!target&&!limits.some(l=>l.dollars_left!=null))return null
  const l=limits.length===1?limits[0]:undefined
  const amount=l&&creditDollars(l,false)
  if(!l||!amount||!['current','old','used_up'].includes(l.state)||
    typeof l.percent_left!=='number'||!Number.isFinite(l.percent_left)||l.percent_left<0||l.percent_left>100||!Number.isFinite(left)||Math.abs(l.percent_left-left)>1e-6||
    typeof l.read_at!=='number'||!Number.isFinite(l.read_at)||l.read_at<=0||l.read_at>now||
    r.observed_at!=null&&r.observed_at!==l.read_at||
    (r.reset_at??r.expires_at??Infinity)<=now)return 'Dollar amount unconfirmed'
  return (!readingValid(r,now)||l.state==='old'?(l.estimated?'Last estimate ':'Last known '):l.estimated?'About ':'')+amount+' left'
}

type Shelf={maker:string;thread:string;confirmed:boolean;rows:Row[];place:number}

export function SpoolRack({s,now}:{s:Snapshot;now:number}){
  // A provider may have several accounts. Only a uniquely bound limit
  // belongs on an account's shelf; never infer ownership from its name.
  const owners=new Map<string,Account|null>(),ids=new Set<string>(),duplicate=new Set<string>(),accounts=s.accounts??[]
  for(const a of accounts){
    if(ids.has(a.id))duplicate.add(a.id)
    ids.add(a.id)
  }
  for(const a of accounts)for(const l of a.limits){
    owners.set(l.id,owners.has(l.id)||!a.id||duplicate.has(a.id)?null:a)
  }
  const shelves=new Map<string,Shelf>(),blank=new Map<string,Row[]>()
  for(const row of Object.entries(s.windows)){
    const [id,r]=row
    if(lastUsed(r,now)===null){
      const why=unread(r)
      blank.set(why,[...(blank.get(why)??[]),row])
      continue
    }
    const account=owners.get(id),key=account?'account:'+account.id:'window:'+id
    const shelf=shelves.get(key)??{maker:account?.name??label(id).owner,confirmed:!!account,place:account?accounts.indexOf(account):accounts.length,
      thread:brandKey(account?account.mark??account.id:label(id).owner)??brandKey(id)??label(id).owner,rows:[]}
    shelf.rows.push(row)
    shelves.set(key,shelf)
  }
  // First the plans that an agent draws from, then all else, both in the order of the accounts, as in the
  // sidebar. Never by what is left or by the age of a reading, so that nothing moves while limits start over.
  const drawn=new Set(Object.values(s.workers).flatMap(w=>w.off?[]:w.windows))
  const later=({rows}:Shelf)=>Number(!rows.some(([id,r])=>drawn.has(id)&&!isCredit(id,r)))
  const sorted=[...shelves].sort(([,a],[,b])=>later(a)-later(b)||a.place-b.place)
  // The app has no name for a limit that only this pool has, and its account does.
  const named=(id:string)=>meterName(id)===id?owners.get(id)?.limits.find(l=>l.id===id)?.name:undefined
  // An unread window is outside its shelf; repeat the confirmed account's name even for built-in meters.
  const called=(id:string)=>{
    const account=owners.get(id),name=account?.limits.find(l=>l.id===id)?.name
    return account&&name?name===account.name?name:account.name+' '+name:meterName(id)
  }
  return <div className="rack">
    {shelves.size>0&&<ul className="shelves" aria-label="Allowance left by provider">{sorted.map(([key,{maker,thread,confirmed,rows}])=>{
      return <li key={key} className="shelf" data-thread={thread}>
        <ul>{rows.map(([id,r])=>{
          const used=lastUsed(r,now)!,left=100-used,clockAhead=r.kind==='observed'&&r.observed_at!=null&&r.observed_at>now,timeUnknown=r.kind==='observed'&&(!Number.isFinite(r.observed_at)||r.observed_at!<=0),old=!readingValid(r,now)||clockAhead||timeUnknown||!!r.doubt,end=endOf(r)
          const context=windowContext(s,id,now)
          const {owner,window}=label(id),credit=isCredit(id,r),length=credit?0:lengthOf(id,r,s,now),run=r.kind!=='observed'&&length&&!old&&!context?.skipForecast?pace(r,length,used,now):null
          const limits=(s.accounts??[]).flatMap(a=>a.limits.filter(l=>l.id===id))
          const observed=!credit&&!old&&!context?.skipForecast&&used<100&&limits.length<=1?observedForecast(r,now,limits[0]):null
          const name=id==='duet-day'?'24-hour credit':id==='duet-week'?'Weekly credit':id==='codex-primary'&&length?length===5*hour?'5 hours':'Weekly':window||named(id)||owner
          const amount=rackDollars(s,id,r,left,now)
          return <li key={id} className={old?'old':undefined} title={percent(left)+' left. '+readAt(r,now)+'. '+(context?.detail??'')}>
            <SpoolGauge left={left} old={old}/>
            <strong className={left<=10?'warn':''}>{about(left)}<span> left</span>{amount&&<small className="rackDollars">{amount}</small>}</strong>
            {name!==maker&&<b>{name}</b>}
            <small title={absolute(end)}>{r.unbegun?(old?'':'Has not started. ')+'Its time begins with the first request':end==null?'No reset date':end<=now?'It has reset since':(credit?'Ends in ':'Resets in ')+until(end,now)}</small>
            {old?<small className={r.error?.startsWith('collector')?'warn':''}>{clockAhead?'Reading clock ahead':timeUnknown?'Reading time unknown':r.doubt?'Reading unconfirmed':r.error&&!/^(?:stale|grant check)/.test(r.error)?unread(r):readAt(r,now)}</small>:run&&<small className={run.gone<Infinity?'warn':''} title={percent(used)+' used in the first '+duration(run.past)}>
              {run.gone<Infinity?'Window runs out in about '+duration(Math.max(60,run.gone-now)):'Window should last until reset'}</small>}
            {observed&&<small className={!observed.sure?'rackConstraint':observed.out?'warn':''} title={forecastPace(observed)}>{!observed.sure?uncertainForecast(observed,!!r.reset_at):
              observed.out?'Window runs out in about '+duration(Math.max(60,observed.out-now)):'Window should last until reset'}</small>}
            {context&&<small className={'rackConstraint'+(context.blocked?' warn':'')} title={context.detail}>{context.summary}</small>}
          </li>
        })}</ul>
        <h3><ResourceName id={thread}>{maker}</ResourceName></h3>
        {!confirmed&&<p className="rackOwnerNote">account unconfirmed</p>}
      </li>})}</ul>}
    {[...blank].map(([why,rows])=><p key={why} className="unreadNote"><SpoolGauge left={null}/><span><b>{rows.map(([id])=>called(id)).join(', ')}</b>: {why[0].toLowerCase()+why.slice(1)}</span></p>)}
    {!shelves.size&&!blank.size&&<p className="caption">No agent here draws from a plan or a credit.</p>}
  </div>
}
