import {createHmac} from 'node:crypto'
import {isIP} from 'node:net'

const origin='https://spoolsf.com'
const upstream='https://ashlr.ai/api/internal/spool-contact'
const fields=new Set(['email','name','team','message','idempotencyKey','website'])
const emailPattern=/^[^\s@]{1,64}@[a-z0-9](?:[a-z0-9-]{0,61}[a-z0-9])?(?:\.[a-z0-9](?:[a-z0-9-]{0,61}[a-z0-9])?)+$/i
const uuidPattern=/^[0-9a-f]{8}-[0-9a-f]{4}-[1-5][0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$/i
const response=(body,status,extra={})=>new Response(JSON.stringify(body),{status,headers:{
  'Content-Type':'application/json; charset=utf-8','Cache-Control':'no-store',
  'Vercel-CDN-Cache-Control':'no-store','X-Content-Type-Options':'nosniff',
  'Cross-Origin-Resource-Policy':'same-origin',...extra}})
const invalid=()=>response({error:'Invalid submission'},400)
const unavailable=()=>response({error:'Could not safely store your message. Please retry or email support@ashlr.ai.'},503)
const jsonType=value=>/^application\/json(?:\s*;\s*charset\s*=\s*utf-8)?$/i.test(value??'')
const object=value=>value!==null&&typeof value==='object'&&!Array.isArray(value)

class TooLarge extends Error {}
async function boundedJson(message,max,signal){
  const length=message.headers.get('content-length')
  if(length!==null){
    if(!/^\d+$/.test(length))throw new Error('length')
    if(Number(length)>max)throw new TooLarge()
  }
  if(!message.body)throw new Error('body')
  const reader=message.body.getReader()
  const cancel=()=>{void reader.cancel().catch(()=>{})}
  signal.addEventListener('abort',cancel,{once:true})
  const decoder=new TextDecoder('utf-8',{fatal:true})
  let text='',size=0,done=false
  try{
    while(true){
      if(signal.aborted)throw new Error('timeout')
      const chunk=await reader.read()
      if(signal.aborted)throw new Error('timeout')
      if(chunk.done){done=true;break}
      size+=chunk.value.byteLength
      if(size>max)throw new TooLarge()
      text+=decoder.decode(chunk.value,{stream:true})
    }
    const value=JSON.parse(text+decoder.decode())
    if(!object(value))throw new Error('object')
    return value
  }finally{
    signal.removeEventListener('abort',cancel)
    if(!done)cancel()
    reader.releaseLock()
  }
}
async function deadline(ms,work){
  const controller=new AbortController()
  let timer
  try{
    return await Promise.race([
      Promise.resolve().then(()=>work(controller.signal)),
      new Promise((_,reject)=>{timer=setTimeout(()=>{controller.abort();reject(new Error('timeout'))},ms)})
    ])
  }finally{clearTimeout(timer);controller.abort()}
}
function normalizedIp(request){
  // Vercel's injected forwarding header only. No client-supplied fallback.
  const raw=request.headers.get('x-vercel-forwarded-for')
  if(!raw||raw!==raw.trim()||!isIP(raw))return null
  if(isIP(raw)===4)return raw
  const ip=new URL('http://['+raw+']').hostname.slice(1,-1)
  const mapped=/^::ffff:([a-f0-9]{1,4}):([a-f0-9]{1,4})$/.exec(ip)
  if(mapped){const a=parseInt(mapped[1],16),b=parseInt(mapped[2],16);return [a>>8,a&255,b>>8,b&255].join('.')}
  return ip
}
function normalize(body){
  if(Object.keys(body).some(key=>!fields.has(key)))return null
  const clean=(value,max)=>{
    if(value===undefined)return undefined
    if(typeof value!=='string')return null
    const text=value.trim()
    return text.length>max?null:text||undefined
  }
  const address=typeof body.email==='string'?body.email.trim():''
  const at=address.lastIndexOf('@')
  const email=at<0?address:address.slice(0,at+1)+address.slice(at+1).toLowerCase()
  const name=clean(body.name,100),team=clean(body.team,100)
  const message=typeof body.message==='string'?body.message.trim():''
  if(email.length>254||!emailPattern.test(email)||name===null||team===null||
    !message||message.length>600||typeof body.idempotencyKey!=='string'||!uuidPattern.test(body.idempotencyKey)||
    (body.website!==undefined&&(typeof body.website!=='string'||body.website.trim()!=='')))return null
  return {email,name,team,message,idempotencyKey:body.idempotencyKey}
}
function receipt(body,status){
  if(!object(body)||Object.keys(body).length!==5||body.success!==true||body.stored!==true||
    typeof body.submissionId!=='string'||!/^CNT-[0-9A-F]{8}$/.test(body.submissionId)||
    typeof body.notified!=='boolean'||typeof body.replayed!=='boolean'||
    status!==(body.replayed?200:201))return null
  return {success:true,stored:true,submissionId:body.submissionId,notified:body.notified,replayed:body.replayed}
}
export function handler({fetcher=fetch,env=process.env,timeoutMs=5000}={}){
  return async function POST(request){
    if(request.method!=='POST')return response({error:'Method not allowed'},405,{'Allow':'POST'})
    if(request.url!==origin+'/api/contact')return response({error:'Not found'},404)
    if(request.headers.get('origin')!==origin)return response({error:'Forbidden'},403)
    if(!jsonType(request.headers.get('content-type')))return response({error:'Invalid submission'},415)
    const secret=env.SPOOL_CONTACT_BRIDGE_SECRET,key=env.SPOOL_CONTACT_IP_HMAC_SECRET
    if(env.VERCEL!=='1'||env.VERCEL_ENV!=='production'||typeof secret!=='string'||secret.length<32||/[\s\x00-\x1f\x7f]/.test(secret)||
      typeof key!=='string'||key.length<32||key===secret)return unavailable()
    let ip
    try{ip=normalizedIp(request)}catch{return unavailable()}
    if(!ip)return unavailable()
    let body
    try{body=normalize(await deadline(timeoutMs,signal=>boundedJson(request,8192,signal)))}
    catch(error){return error instanceof TooLarge?response({error:'Invalid submission'},413):invalid()}
    if(!body)return invalid()
    try{
      const clientIpDigest=createHmac('sha256',key).update('spool-contact-ip-v1\0'+ip).digest('hex')
      return await deadline(timeoutMs,async signal=>{
        const out=await fetcher(upstream,{method:'POST',redirect:'error',cache:'no-store',signal,
          headers:{'Content-Type':'application/json','Authorization':'Bearer '+secret},
          body:JSON.stringify({...body,clientIpDigest})})
        if(out.status===409||out.status===429){
          void out.body?.cancel().catch(()=>{})
          const after=out.headers.get('retry-after')
          const retry=out.status===429&&/^[1-9]\d{0,2}$/.test(after??'')&&Number(after)<=600?{'Retry-After':after}:{}
          return response({error:out.status===409?'Submission key already used for different data':'Please wait before retrying.'},out.status,retry)
        }
        if((out.status!==200&&out.status!==201)||!jsonType(out.headers.get('content-type'))){
          void out.body?.cancel().catch(()=>{})
          return unavailable()
        }
        const confirmed=receipt(await boundedJson(out,2048,signal),out.status)
        return confirmed?response(confirmed,out.status):unavailable()
      })
    }catch{return unavailable()}
  }
}
export const POST=handler()
