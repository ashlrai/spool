// Shared, dependency-free public count projection and bounded response reader.
// The published file has more than what is passed on here, and gets longer by some 150 KB a year.
const MAX_BYTES=256*1024, MAX_HISTORY=1024, MAX_PACE=8192, QUARTER=900, DAY=86400
export const MAX_FILE=2*1024*1024
const integer=n=>Number.isSafeInteger(n)&&n>=0
const date=value=>typeof value==='string'&&/^\d{4}-\d\d-\d\dT\d\d:\d\d:\d\dZ$/.test(value)&&Number.isFinite(Date.parse(value))&&new Date(value).toISOString().replace('.000Z','Z')===value?Date.parse(value):NaN
const whole=n=>n.toLocaleString('en-US')
const stamp=at=>new Date(at).toLocaleDateString('en-US',{month:'long',day:'numeric',year:'numeric',timeZone:'UTC'})+' at '+new Date(at).toISOString().slice(11,16)+' UTC'
export const route='/api/latest-numbers'
export const starRoute='/api/latest-stars'

// A dated scalar only; never publish the history or infer an increasing star count.
function starDate(value){
  if(typeof value!=='string'||!/^\d{4}-\d\d-\d\dT\d\d:\d\d:\d\d(?:\.\d{3})?Z$/.test(value))return NaN
  const time=Date.parse(value)
  return Number.isFinite(time)&&new Date(time).toISOString()===(value.includes('.')?value:value.slice(0,-1)+'.000Z')?time:NaN
}
export function starSnapshot(n,{now=Infinity}={}){
  if(n?.repository!=='ashlrai/spool')return null
  const start=starDate(n.started_at),end=starDate(n.read_at)
  if(!Number.isFinite(start)||!Number.isFinite(end)||start>end)return null
  const history=n.star_history
  let count,observed_at
  if(Object.hasOwn(n,'stars')){
    count=n.stars;observed_at=n.read_at
    if(Object.hasOwn(n,'star_history')){
      if(history?.kind!=='observed_github_counts'||history.count!==count)return null
      observed_at=history.observed_at
    }
  }else if(Object.hasOwn(n,'star')&&!Object.hasOwn(n,'star_history')){
    count=n.star?.count;observed_at=n.star?.observed_at
  }
  const observed=starDate(observed_at)
  return integer(count)&&Number.isFinite(observed)&&observed>=end&&observed<=end+20*60*1000&&observed<=now+60000?{count,observed_at}:null
}

// Dated observed file requests, not installations. Assets stay in the public
// source receipt; only reconciled bounded counters leave this projection.
const systems=['macOS','Linux','Windows']
export function downloadSnapshot(n,{now=Date.now()}={}){
  if(n?.repository!=='ashlrai/spool'||n.branch!=='main')return null
  const d=n.downloads,end=date(n.read_at),observed=date(d?.observed_at)
  if(d?.kind!=='github_release_assets'||!integer(d.total)||!Number.isFinite(end)||!Number.isFinite(observed)||
    observed<end||observed>now+60000||!d.platforms||Object.keys(d.platforms).length!==systems.length)return null
  const rows=systems.map(system=>d.platforms[system])
  if(!rows.every(row=>row&&Object.keys(row).length===2&&integer(row.app)&&integer(row.cli)))return null
  const total=rows.reduce((sum,row)=>sum+row.app+row.cli,0)
  if(!integer(total)||total!==d.total)return null
  return {kind:d.kind,observed_at:d.observed_at,total,platforms:Object.fromEntries(systems.map((system,i)=>[system,{app:rows[i].app,cli:rows[i].cli}]))}
}

function byDay(rows){
  const days=new Map()
  for(const [at,a,v] of rows){
    const day=Math.floor(at/DAY),sum=days.get(day)??{rows:0,all:0,verified:0}
    days.set(day,{rows:sum.rows+1,all:sum.all+a,verified:sum.verified+v})
  }
  return days
}

// Accept only reconciled public model rows. A syntactically valid SHA is not
// independent authentication of the underlying main commit.
export function project(n,{floor=null,now=Date.now()}={}) {
  if(!n||n.version!==1||n.repository!=='ashlrai/spool'||n.branch!=='main'||typeof n.commit!=='string'||!/^([a-f0-9]{40})$/.test(n.commit)||
    !integer(n.changes)||!integer(n.verified)||n.verified>n.changes) return null
  const start=date(n.started_at), end=date(n.read_at)
  if(!Number.isFinite(start)||!Number.isFinite(end)||start>end||end>now+60000||
    (floor&&(n.started_at!==floor.started_at||end<=date(floor.read_at)||n.changes<floor.changes||n.verified<floor.verified)))return null
  const rows=n.history?.rows, pace=n.pace?.rows
  if(!['hour','day','week'].includes(n.history?.step)||!Array.isArray(rows)||!rows.length||rows.length>MAX_HISTORY||
    n.pace?.bucket_seconds!==QUARTER||!Array.isArray(pace)||pace.length>MAX_PACE)return null
  const span={hour:3600,day:86400,week:604800}[n.history.step]*1000
  let previous=-Infinity, all=0, verified=0
  const history=[]
  for(const row of rows){
    if(!Array.isArray(row)||row.length!==4)return null
    const [at,c,v]=row,t=date(at)
    if(!Number.isFinite(t)||t<=previous||t<start-span||t>end||!integer(c)||!integer(v)||c<all||v<verified||v>c||c>n.changes||v>n.verified)return null
    previous=t;all=c;verified=v;history.push([at,c,v,null])
  }
  if(previous!==end||all!==n.changes||verified!==n.verified)return null
  previous=-1;all=verified=0
  const pieces=[]
  for(const row of pace){
    if(!Array.isArray(row)||row.length!==3)return null
    const [at,a,v]=row
    if(!integer(at)||at%QUARTER||at<=previous||at<Math.floor(start/1000/QUARTER)*QUARTER||at>end/1000||!integer(a)||a===0||!integer(v)||v>a)return null
    previous=at;all+=a;verified+=v;if(!integer(all)||!integer(verified))return null
    pieces.push([at,a,v])
  }
  if(all!==n.changes||verified!==n.verified)return null
  // A newer receipt must not rewrite a closed earlier quarter's landing count.
  // A recorded check can be discovered later, but must not disappear. A day of
  // more than a month ago is one row, so there the whole day has to agree.
  if(floor){
    const closed=Math.floor(date(floor.read_at)/1000/QUARTER)*QUARTER
    const old=floor.pace.rows.filter(([at])=>at<closed), before=byDay(old), after=byDay(pieces)
    const byTime=new Map(pieces.map(row=>[row[0],row]))
    for(const [at,a,v] of old){
      const next=byTime.get(at), day=Math.floor(at/DAY), was=before.get(day), is=after.get(day)
      if(next&&next[1]===a&&next[2]>=v)continue
      const over=(day+1)*DAY<=closed
      if(is?.rows!==1||(over?is.all!==was.all:is.all<was.all)||is.verified<was.verified)return null
    }
  }
  const star=starSnapshot(n,{now}),downloads=downloadSnapshot(n,{now})
  return {version:1,repository:n.repository,branch:n.branch,commit:n.commit,started_at:n.started_at,read_at:n.read_at,changes:n.changes,verified:n.verified,
    history:{step:n.history.step,rows:history},pace:{bucket_seconds:QUARTER,rows:pieces},...(star&&{star}),...(downloads&&{downloads})}
}

// No redirects, no user headers, no credentials. Limit decoded bytes even
// when Content-Length is absent, compressed, or incorrect.
const abortable=(get,signal)=>new Promise((resolve,reject)=>{
  if(signal.aborted){reject(signal.reason);return}
  const stop=()=>reject(signal.reason)
  signal.addEventListener('abort',stop,{once:true})
  Promise.resolve().then(()=>{signal.throwIfAborted();return get()}).then(resolve,reject).finally(()=>signal.removeEventListener('abort',stop))
})
export async function readCount(fetcher,url,{plain=false,most=MAX_BYTES,signal=AbortSignal.timeout(2000)}={}){
  const response=await abortable(()=>fetcher(url,{method:'GET',headers:{Accept:'application/json'},credentials:'omit',redirect:'error',referrerPolicy:'no-referrer',signal}),signal)
  if(!response.body)return null
  const type=(response.headers.get('content-type')??'').split(';')[0].trim().toLowerCase()
  const declared=response.headers.get('content-length')
  if(!response.ok||response.redirected||type!=='application/json'&&!(plain&&type==='text/plain')||declared!==null&&(!/^\d+$/.test(declared)||Number(declared)>most)){
    void response.body.cancel().catch(()=>{});return null
  }
  const reader=response.body.getReader(), decoder=new TextDecoder('utf-8',{fatal:true})
  let bytes=0, text=''
  try{
    for(;;){
      signal.throwIfAborted()
      const {done,value}=await abortable(()=>reader.read(),signal)
      signal.throwIfAborted()
      if(done)break
      if(!(value instanceof Uint8Array)||(bytes+=value.byteLength)>most)return null
      text+=decoder.decode(value,{stream:true})
    }
    text+=decoder.decode()
    return JSON.parse(text)
  }finally{void reader.cancel().catch(()=>{});reader.releaseLock()}
}

// A fresh GitHub observation has no dependency on the dated build receipt.
export function liveStar(n,{now=Date.now()}={}){
  const observed=starDate(n?.observed_at)
  return n?.repository==='ashlrai/spool'&&integer(n.count)&&Number.isFinite(observed)&&observed<=now+60000
    ?{count:n.count,observed_at:n.observed_at}:null
}
// Missing or invalid star evidence leaves its own dated count unchanged, even
// when the work count advances. A later observation may be smaller (an unstar).
export function paintStar(doc,n){
  return paintStarObservation(doc,starSnapshot(n))
}
function paintStarObservation(doc,star){
  const total=doc.querySelector('[data-latest-star-total]'),note=doc.querySelector('#star-date')
  if(!star||!total||!note)return false
  const prior=starDate(note.querySelector('time')?.getAttribute('datetime'))
  if(Number.isFinite(prior)&&starDate(star.observed_at)<=prior)return false
  const time=doc.createElement('time')
  time.setAttribute('data-latest-star-at','')
  time.setAttribute('datetime',star.observed_at)
  time.textContent=stamp(star.observed_at)
  total.textContent=whole(star.count)+(star.count===1?' star':' stars')
  total.hidden=false
  note.replaceChildren('Counted ',time)
  return true
}

// Prepare complete numeric/text updates before mutating the homepage.
// The path comes only from validated finite monotonic counted rows.
export function paintHome(doc,n){
  const curve=doc.querySelector('[data-latest-curve]'), total=doc.querySelector('[data-latest-total]'), at=doc.querySelector('[data-latest-at]')
  const path=curve?.querySelector('path'), label=curve?.querySelector('[data-latest-label]')
  if(!curve||!total||!at||!path||!label)return false
  const start=date(n.history.rows[0][0]), end=date(n.read_at)
  const d='M'+n.history.rows.map(([t,,v])=>((date(t)-start)/Math.max(end-start,1)*60+3).toFixed(1)+' '+(19-v/Math.max(n.verified,1)*14).toFixed(1)).join('L')
  const count=whole(n.verified)+' verified changes', when=stamp(n.read_at)
  path.setAttribute('d',d);label.textContent=count
  curve.setAttribute('title','Count of '+when);curve.setAttribute('aria-label',count+', count of '+when)
  total.textContent=whole(n.verified)+' of '+whole(n.changes)+' changes passed their checks before landing'
  at.textContent=when;at.setAttribute('datetime',n.read_at)
  paintStar(doc,n)
  return true
}

// The dated page and Markdown stay complete without script. Only paint an
// existing section, and only with a newer independent observation.
export function paintDownloads(doc,n){
  const d=n.downloads,section=doc.querySelector('[data-downloads]')
  if(!d||!section)return false
  const total=section.querySelector('[data-download-total]'), at=section.querySelector('[data-download-at]'),
    note=section.querySelector('[data-download-note]'), cells=[...section.querySelectorAll('[data-download-cell]')]
  const prior=date(at?.getAttribute('datetime'))
  if(!total||!at||!note||cells.length!==8||!Number.isFinite(prior)||date(d.observed_at)<=prior)return false
  const rows=systems.map(system=>d.platforms[system]),apps=rows.reduce((sum,row)=>sum+row.app,0),tools=rows.reduce((sum,row)=>sum+row.cli,0)
  const values=[...rows.flatMap(row=>[row.app,row.cli]),apps,tools]
  total.textContent=whole(d.total)+(d.total===1?' file request':' file requests')
  at.setAttribute('datetime',d.observed_at);at.textContent=stamp(d.observed_at)
  note.textContent='Latest accepted download receipt: '
  cells.forEach((cell,i)=>{cell.textContent=whole(values[i])})
  return true
}

// Reconstruct every nonempty quarter before checking the dated receipt.
function buildReceipt(doc,rows){
  try{
    const snapshot=JSON.parse(doc.querySelector('[data-latest-receipt]')?.textContent??'null')
    if(rows){
      if(!Array.isArray(rows.pace)||rows.pace.length>MAX_PACE)return null
      let at=0
      snapshot.history.rows=rows.history
      snapshot.pace.rows=rows.pace.map(row=>Array.isArray(row)&&row.length===3&&integer(row[0])
        ?[at+=row[0]*QUARTER,row[1],row[2]]:null)
    }
    return project(snapshot,{now:Infinity})
  }catch{return null}
}

// A single poll at most each minute. Hidden tabs and unrelated pages do not
// make requests; failures retain the prior dated render and do not retry early.
export function controller({doc,location,fetcher,clock=Date.now,paint=paintHome,pace,rows}){
  const home=location.pathname==='/'&&!new URLSearchParams(location.search??'').has('look'), numbers=location.pathname==='/numbers'
  let floor=buildReceipt(doc,rows)
  let last=-Infinity,busy=false
  const report=message=>{
    if(!numbers||doc.visibilityState!=='visible')return
    const status=doc.querySelector('[data-latest-status]')
    if(status)status.textContent=message+(clock()-date(floor?.read_at)>=45*60000?' The latest accepted landing count is at least 45 minutes old.':'')
  }
  const unchanged=()=>report('No newer valid count was accepted. The receipt above is still shown; the dated build snapshot and proof are unchanged.')
  const eligible=()=>Boolean(floor&&(home||numbers))
  const poll=async()=>{
    const now=clock()
    if(!eligible()||doc.visibilityState!=='visible'||busy||now-last<60000)return false
    last=now;busy=true
    try{
      const n=project(await readCount(fetcher,location.origin+route),{floor,now:clock()})
      if(!n||doc.visibilityState!=='visible'){unchanged();return false}
      if(!(home?paint(doc,n):pace?.(n))){unchanged();return false}
      if(numbers)paintDownloads(doc,n)
      floor=n;report('A newer validated receipt is shown above. The dated build snapshot and reproducible proof are unchanged.');return true
    }catch{unchanged();return false}finally{busy=false}
  }
  return {eligible,poll,receipt:()=>floor}
}

// Home's star count follows the public GitHub repository separately, even
// when the verified-work receipt has not changed. Never poll hidden tabs.
export function starController({doc,location,fetcher,clock=Date.now}){
  const home=location.origin==='https://spoolsf.com'&&location.pathname==='/'&&!new URLSearchParams(location.search??'').has('look')
  const eligible=()=>Boolean(home&&doc.querySelector('[data-latest-star-total]')&&doc.querySelector('#star-date'))
  let last=-Infinity,busy=false
  const poll=async()=>{
    const now=clock()
    if(!eligible()||doc.visibilityState!=='visible'||busy||now-last<60000)return false
    last=now;busy=true
    try{
      const reading=liveStar(await readCount(fetcher,location.origin+starRoute),{now:clock()})
      return doc.visibilityState==='visible'&&paintStarObservation(doc,reading)
    }catch{return false}finally{busy=false}
  }
  return {eligible,poll}
}

export function boot(win,doc,fetcher,rows){
  const state=controller({doc,location:win.location,fetcher,rows,pace:n=>{
    const panel=doc.querySelector('[data-pace-panel]')
    if(!panel)return false
    const detail={receipt:n,accepted:false}
    panel.dispatchEvent(new win.CustomEvent('spool:latest-count',{detail}))
    return detail.accepted
  }})
  const stars=starController({doc,location:win.location,fetcher})
  if(!state.eligible()&&!stars.eligible())return null
  const poll=()=>{void state.poll();void stars.poll()}
  doc.addEventListener('visibilitychange',poll)
  win.addEventListener('focus',poll)
  win.addEventListener('pageshow',poll)
  win.setInterval(poll,60000)
  poll()
  return state
}
