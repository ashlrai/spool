// Exact prior synthetic SQL contract mock, no DB.
export function rig(){
 let data={},tail=Promise.resolve(),fault=null
 function query(d,sql,args){
  const obj=(keys)=>Object.fromEntries(keys.split(' ').map((k,i)=>[k,args[i]]))
  let row
  if(sql.startsWith('INSERT INTO review_intent(')){if(!d.intent){d.intent=obj('account owner customer request reference idem accepted digest terms body_sha');row={request:d.intent.request}}}
  else if(sql.startsWith('INSERT INTO review_offer(')){d.offer??=obj('owner customer request session accepted terms digest mode subtotal');d.offer.subtotal=String(d.offer.subtotal)}
  else if(sql.startsWith('INSERT INTO review_intent_binding(')){if(fault==='binding')throw Error('constraint');d.binding??=obj('account owner customer session request reference digest binding_sha')}
  else if(sql.includes('JOIN review_intent i')){if(d.binding&&d.intent)row={...d.intent,...d.binding}}
  else if(sql.includes('FROM review_intent_binding WHERE'))row=d.binding
  else if(sql.includes('FROM review_intent WHERE'))row=d.intent
  else if(sql.includes('FROM review_offer WHERE'))row=d.offer
  else throw Error('unknown synthetic SQL')
  return {rows:row?[row]:[]}
 }
 const db={query:async(sql,args)=>query(data,sql,args),transaction:fn=>{
  const op=tail.then(async()=>{const copy=structuredClone(data),r=await fn({query:async(s,a)=>query(copy,s,a)})
   data=copy;if(fault==='ack'){fault=null;throw Error('unknown commit')}return r})
  tail=op.catch(()=>{});return op
 }}
 return {db,state:()=>structuredClone(data),fault:x=>{fault=x}}
}
