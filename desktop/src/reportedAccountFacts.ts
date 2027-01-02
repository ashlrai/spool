// Owner-entered presentation facts, never a balance, a route, or an authorization.
export type ReportedBalance = {meter:string; unit:'percent_used'|'USD_left'|'EUR_left'|'GBP_left'; value:string; observedAt:string; boundary:'reset'|'expiry'|'unknown'; date:string; zone:'unknown'|'UTC'}
export type Facts = {fee:string;cap:string;currency:'USD'|'EUR'|'GBP';period:'monthly'|'daily'|'weekly'|'total'|'unknown';state:'unknown'|'enabled'|'disabled';enforcement:'unknown'|'hard'|'soft';asOf:string; balances?:ReportedBalance[]}
export const blank:Facts={fee:'',cap:'',currency:'USD',period:'unknown',state:'unknown',enforcement:'unknown',asOf:''}
const money=(value:unknown):value is string=>typeof value==='string'&&(value===''||/^(0|[1-9]\d{0,8})(\.\d{1,2})?$/.test(value))
const instant=(value:unknown):value is string=>typeof value==='string'&&/^\d{4}-\d{2}-\d{2}T\d{2}:\d{2}:\d{2}\.\d{3}Z$/.test(value)&&Number.isFinite(Date.parse(value))&&new Date(value).toISOString()===value
function dateOnly(value:unknown):value is string{
  if(typeof value!=='string'||!/^\d{4}-\d{2}-\d{2}$/.test(value))return false
  const [y,m,d]=value.split('-').map(Number),leap=y%4===0&&(y%100!==0||y%400===0)
  return y>0&&m>=1&&m<=12&&d>=1&&d<=[31,leap?29:28,31,30,31,30,31,31,30,31,30,31][m-1]
}
const percentage=(value:unknown):value is string=>typeof value==='string'&&(value===''||/^(0|[1-9]\d?)(\.\d{1,6})?$|^100(?:\.0{1,6})?$/.test(value))
export const blankBalance:ReportedBalance={meter:'',unit:'percent_used',value:'',observedAt:'',boundary:'unknown',date:'',zone:'unknown'}
export function validBalance(value:unknown):value is ReportedBalance{
  if(!value||typeof value!=='object')return false
  const b=value as ReportedBalance
  return Object.keys(b).length===7&&typeof b.meter==='string'&&/^[A-Za-z0-9][A-Za-z0-9 ._/-]{0,47}$/.test(b.meter)&&b.meter.trim()===b.meter&&
    ['percent_used','USD_left','EUR_left','GBP_left'].includes(b.unit)&&(b.unit==='percent_used'?percentage(b.value):money(b.value))&&instant(b.observedAt)&&
    ['reset','expiry','unknown'].includes(b.boundary)&&['unknown','UTC'].includes(b.zone)&&
    (b.date===''?b.zone==='unknown':b.boundary!=='unknown'&&dateOnly(b.date))
}
function validBalances(value:unknown):value is ReportedBalance[]{
  return Array.isArray(value)&&value.length<=8&&value.every(validBalance)&&new Set(value.map(b=>b.meter.toLowerCase())).size===value.length
}
/** Only presentations consume these fields. An owner report is not a provider admission. */
export function describeBalance(b:ReportedBalance,now:number,used=false){
  const at=Date.parse(b.observedAt)/1000,ahead=!Number.isFinite(now)||at>now,fresh=!ahead&&now-at<300
  const status=ahead?'Time unconfirmed':fresh?'Reported':'Old report'
  let amount=b.value===''?'unknown':b.unit.slice(0,3)+' '+b.value+' left'
  if(b.unit==='percent_used'&&b.value!==''){
    const [whole,part='']=b.value.split('.'),left=100_000_000-Number(whole)*1_000_000-Number(part.padEnd(6,'0'))
    const decimal=(left/1_000_000).toFixed(6).replace(/\.?0+$/,'')
    amount=used?b.value+'% used':(decimal||'0')+'% left'
  }
  const boundary=b.boundary==='reset'?'Reset':b.boundary==='expiry'?'Expiry':'Boundary'
  const date=!ahead&&b.date?boundary+' '+b.date+(b.zone==='UTC'?' UTC':'')+', time unknown':boundary+' date unknown'
  const quantity=ahead?'unknown':amount
  const label=status+': '+b.meter+' '+quantity
  const detail=label+'. '+date+'. Owner reported '+b.observedAt+'; not a usable limit.'
  return {label,date,detail,short:status+': '+quantity,meter:b.meter,boundary:!ahead&&b.date?boundary+' '+b.date+' (date only)':boundary+' date unknown'}
}
export function valid(value:unknown):value is Facts{
  if(!value||typeof value!=='object')return false
  const f=value as Facts
  return (Object.keys(f).length===7&&!('balances' in f)||Object.keys(f).length===8&&validBalances(f.balances))&&money(f.fee)&&money(f.cap)&&['USD','EUR','GBP'].includes(f.currency)&&
    ['monthly','daily','weekly','total','unknown'].includes(f.period)&&['unknown','enabled','disabled'].includes(f.state)&&
    ['unknown','hard','soft'].includes(f.enforcement)&&instant(f.asOf)
}
type AccountIdentity={id:string;kind:string;maker?:string;groups:string[];uses?:string}
export function identity(token:string,pool:string,a:AccountIdentity){
  if(!token||!pool||!a.id||a.uses||!['Subscription','Organization','API credit'].includes(a.kind))return ''
  return JSON.stringify([token,pool,a.id,a.kind,a.maker??'',a.groups.slice().sort()])
}
/** Bare IDs may be shared by a subscription and a separate organization. */
export function uniqueIdentity(token:string,pool:string,a:AccountIdentity,accounts:readonly AccountIdentity[]){
  const id=identity(token,pool,a)
  return id&&accounts.filter(other=>identity(token,pool,other)===id).length===1?id:''
}
export async function key(scope:string){
  if(!scope||!globalThis.crypto?.subtle)return ''
  const bytes=await crypto.subtle.digest('SHA-256',new TextEncoder().encode(scope))
  return 'spool.reported-facts.v3:'+Array.from(new Uint8Array(bytes),b=>b.toString(16).padStart(2,'0')).join('')
}
type Store=Pick<Storage,'getItem'|'setItem'|'removeItem'>
const storageKey=(k:string)=>/^spool\.reported-facts\.v3:[0-9a-f]{64}$/.test(k)
export function read(store:Store,k:string):Facts|null{
  try{if(!storageKey(k))return null;const f=JSON.parse(store.getItem(k)??'null');return valid(f)?f:null}catch{return null}
}
export function write(store:Store,k:string,f:Facts|null):boolean{
  try{if(!storageKey(k)||f!==null&&!valid(f))return false;if(f===null)store.removeItem(k);else store.setItem(k,JSON.stringify(f));return true}catch{return false}
}
export function summary(f:Facts){
  const amount=(s:string)=>s===''?'unknown':f.currency+' '+s
  return ['Reported monthly plan fee: '+amount(f.fee),'Reported provider cap: '+amount(f.cap)+' ('+f.period+', '+f.enforcement+' enforcement)','Reported provider state: '+f.state,'Owner entered '+f.asOf.slice(0,10)+' UTC. Not an observed balance or a Spool setting.']
}
