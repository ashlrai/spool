// Owner-entered presentation facts, never a balance, a route, or an authorization.
export type Facts = {fee:string;cap:string;currency:'USD'|'EUR'|'GBP';period:'monthly'|'daily'|'weekly'|'total'|'unknown';state:'unknown'|'enabled'|'disabled';enforcement:'unknown'|'hard'|'soft';asOf:string}
export const blank:Facts={fee:'',cap:'',currency:'USD',period:'unknown',state:'unknown',enforcement:'unknown',asOf:''}
const money=(value:unknown):value is string=>typeof value==='string'&&(value===''||/^(0|[1-9]\d{0,8})(\.\d{1,2})?$/.test(value))
export function valid(value:unknown):value is Facts{
  if(!value||typeof value!=='object')return false
  const f=value as Facts
  return Object.keys(f).length===7&&money(f.fee)&&money(f.cap)&&['USD','EUR','GBP'].includes(f.currency)&&
    ['monthly','daily','weekly','total','unknown'].includes(f.period)&&['unknown','enabled','disabled'].includes(f.state)&&
    ['unknown','hard','soft'].includes(f.enforcement)&&typeof f.asOf==='string'&&/^\d{4}-\d{2}-\d{2}T\d{2}:\d{2}:\d{2}\.\d{3}Z$/.test(f.asOf)&&
    Number.isFinite(Date.parse(f.asOf))&&new Date(f.asOf).toISOString()===f.asOf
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
