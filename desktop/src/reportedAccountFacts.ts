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

type Account = {id:string;name:string;kind:string;mark?:string}
type Source = 'grok-team'|'grok-personal'|'duet'
type Meter = {name:string;unit:ReportedBalance['unit']|'state'|'renewal';surface:'team-billing'|'bot-usage'|'personal-usage'|'duet-usage'}
const schemas:Record<Source,Record<string,Meter>>={
  'grok-team':{primary:{name:'Grok Models monthly',unit:'percent_used',surface:'team-billing'},other:{name:'Other Models monthly',unit:'percent_used',surface:'team-billing'},bot:{name:'Bot weekly',unit:'percent_used',surface:'bot-usage'},credit:{name:'Promotional credit',unit:'USD_left',surface:'team-billing'},overage:{name:'Additional usage',unit:'state',surface:'team-billing'}},
  'grok-personal':{weekly:{name:'Personal weekly',unit:'percent_used',surface:'personal-usage'},bot:{name:'Bot weekly',unit:'percent_used',surface:'bot-usage'},credit:{name:'Promotional credit',unit:'USD_left',surface:'personal-usage'},overage:{name:'Additional usage',unit:'state',surface:'personal-usage'}},
  duet:{daily:{name:'Duet daily promotion',unit:'USD_left',surface:'duet-usage'},weekly:{name:'Duet weekly promotion',unit:'USD_left',surface:'duet-usage'},renewal:{name:'Duet weekly renewal',unit:'renewal',surface:'duet-usage'},expiry:{name:'Duet promotion',unit:'USD_left',surface:'duet-usage'},claude:{name:'Shared Claude weekly',unit:'percent_used',surface:'duet-usage'}}
}
const exact=(v:unknown,keys:string[]):v is Record<string,unknown>=>!!v&&typeof v==='object'&&!Array.isArray(v)&&Object.keys(v).length===keys.length&&keys.every(k=>Object.prototype.hasOwnProperty.call(v,k))
const named=(v:unknown):v is string=>typeof v==='string'&&v.length>=1&&v.length<=120&&v.trim()===v&&!/[\x00-\x1f\x7f]/.test(v)
const sourceNames:Record<Source,string>={'grok-team':'Grok Team (reported)', 'grok-personal':'Grok personal (reported)',duet:'Claude Duet (reported)'}
type Preview={source:string;rows:string[];missing:string[]}
/** A pasted display-only receipt. Matching an owner-supplied label is not provider authentication. */
export function previewReport(text:string,account:Account,expectedAccount:string,expectedWorkspace:string,now:number):Preview|null{
  if(text.length>16384||!named(expectedAccount)||!named(expectedWorkspace)||account.kind!=='Subscription')return null
  try{
    const r:unknown=JSON.parse(text)
    if(!exact(r,['version','source','account','readings'])||r.version!==1||typeof r.source!=='string'||!Object.hasOwn(schemas,r.source))return null
    const source=r.source as Source,schema=schemas[source],id=r.account
    if((source==='duet'?account.mark!=='claude-code'&&account.mark!=='claude-duet':account.mark!=='grok')||
      !exact(id,['id','name','providerAccount','workspace'])||id.id!==account.id||id.name!==account.name||id.providerAccount!==expectedAccount||id.workspace!==expectedWorkspace||
      !Array.isArray(r.readings)||!r.readings.length||r.readings.length>Object.keys(schema).length)return null
    const seen=new Set<string>(),rows:string[]=[]
    for(const reading of r.readings){
      if(!exact(reading,['id','surface','value','observedAt','boundary'])||typeof reading.id!=='string'||!Object.hasOwn(schema,reading.id)||seen.has(reading.id)||typeof reading.value!=='string'||
      !exact(reading.boundary,['kind','date','zone']))return null
      seen.add(reading.id)
      const meter=schema[reading.id]
      if(reading.surface!==meter.surface)return null
      const b={meter:meter.name,unit:meter.unit==='state'?'USD_left':meter.unit==='renewal'?'USD_left':meter.unit,value:meter.unit==='state'?'':reading.value,observedAt:reading.observedAt,boundary:reading.boundary.kind,date:reading.boundary.date,zone:reading.boundary.zone}
      if(!validBalance(b))return null
      if(meter.unit==='state'&&!['enabled','disabled','unknown'].includes(reading.value))return null
      if(meter.unit==='state'&&b.boundary!=='unknown')return null
      if(reading.id==='credit'&&b.boundary==='reset'||reading.id==='expiry'&&b.boundary!=='expiry'||reading.id==='expiry'&&b.value!=='')return null
      const described=describeBalance(b,now)
      const future=Date.parse(b.observedAt)/1000>now||!Number.isFinite(now)
      const status=future?'Time unconfirmed':now-Date.parse(b.observedAt)/1000<300?'Reported':'Old report'
      const info=meter.unit==='state'?meter.name+': '+(future?'unknown':reading.value):
        meter.unit==='renewal'?meter.name+': '+(future||!reading.value?'unknown':'USD '+reading.value+' (renewal amount, not current balance)'):null
      rows.push((info?status+': '+info+'. '+described.boundary:described.label+'. '+described.boundary)+'. Reported '+b.observedAt+' via '+meter.surface+'.')
    }
    return {source:sourceNames[source],rows,missing:Object.entries(schema).filter(([k])=>!seen.has(k)).map(([,m])=>m.name)}
  }catch{return null}
}
