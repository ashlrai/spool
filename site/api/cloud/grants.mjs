// Per-user encrypted grants, the connect flow's store. The laptop vault is
// never uploaded: a grant is a scoped copy of one key the person allowed.
// Each grant has its own data key, wrapped by SPOOL_CLOUD_KMS_KEY, so the row
// alone is useless. A grant is unwrapped only in memory, only on that user's
// factory runtime. Replies and logs carry grant_id and scope, never a value.
import {createCipheriv,createDecipheriv,randomBytes} from 'node:crypto'

const VERSION=1
const NONCE=12,TAG=16,DATA_KEY=32,WRAPPED=DATA_KEY+TAG
const id=/^[A-Za-z][A-Za-z0-9_-]{0,63}$/
const label=/^[\w.:-]{1,64}$/
const host=/^[a-z0-9](?:[a-z0-9.-]{0,251}[a-z0-9])?(?::[0-9]{1,5})?$/i
const object=value=>value!==null&&typeof value==='object'&&!Array.isArray(value)

export class Invalid extends Error {}

const aadWrap=(userId,grantId)=>Buffer.from(`spool-cloud-grant-wrap-v1|${userId}|${grantId}`)
const aadData=(userId,grantId,scope)=>Buffer.from(`spool-cloud-grant-v1|${userId}|${grantId}|${scope}`)

export function kmsKey(env=process.env){
  const text=env.SPOOL_CLOUD_KMS_KEY
  if(typeof text!=='string')return null
  const key=Buffer.from(text,'base64')
  return key.length===32&&key.toString('base64')===text?key:null
}

function box(key,nonce,aad,plain){
  const cipher=createCipheriv('chacha20-poly1305',key,nonce,{authTagLength:TAG})
  cipher.setAAD(aad,{plaintextLength:plain.length})
  return Buffer.concat([cipher.update(plain),cipher.final(),cipher.getAuthTag()])
}
function unbox(key,nonce,aad,data){
  const cipher=createDecipheriv('chacha20-poly1305',key,nonce,{authTagLength:TAG})
  cipher.setAAD(aad,{plaintextLength:data.length-TAG})
  cipher.setAuthTag(data.subarray(-TAG))
  return Buffer.concat([cipher.update(data.subarray(0,-TAG)),cipher.final()])
}

export function grantShape(value){
  if(!object(value)||Object.keys(value).some(key=>!['hosts','secret'].includes(key)))throw new Invalid('grant fields')
  if(typeof value.secret!=='string'||!value.secret||value.secret.length>8192)throw new Invalid('secret')
  if(!Array.isArray(value.hosts)||value.hosts.length===0||value.hosts.length>32||
    value.hosts.some(entry=>typeof entry!=='string'||!host.test(entry)))throw new Invalid('hosts')
  return {hosts:[...new Set(value.hosts.map(entry=>entry.toLowerCase()))],secret:value.secret}
}

const fields=({userId,grantId,scope})=>typeof userId==='string'&&id.test(userId)&&
  typeof grantId==='string'&&id.test(grantId)&&typeof scope==='string'&&label.test(scope)

export function seal(key,{userId,grantId,scope,grant}){
  if(!Buffer.isBuffer(key)||key.length!==32||!fields({userId,grantId,scope}))throw new Invalid('fields')
  const data=randomBytes(DATA_KEY),wrapNonce=randomBytes(NONCE),dataNonce=randomBytes(NONCE)
  const wrapped=Buffer.concat([wrapNonce,box(key,wrapNonce,aadWrap(userId,grantId),data)])
  const body=Buffer.concat([dataNonce,box(data,dataNonce,aadData(userId,grantId,scope),Buffer.from(JSON.stringify(grantShape(grant))))])
  data.fill(0)
  return Buffer.concat([Buffer.from([VERSION]),wrapped,body]).toString('base64')
}

export function open(key,{userId,grantId,scope,ciphertext}){
  if(!Buffer.isBuffer(key)||key.length!==32||!fields({userId,grantId,scope})||typeof ciphertext!=='string')throw new Invalid('fields')
  let raw
  try{raw=Buffer.from(ciphertext,'base64')}catch{throw new Invalid('ciphertext')}
  if(raw.length<1+NONCE+WRAPPED+NONCE+TAG+1||raw[0]!==VERSION||raw.toString('base64')!==ciphertext)throw new Invalid('ciphertext')
  let data
  try{data=unbox(key,raw.subarray(1,1+NONCE),aadWrap(userId,grantId),raw.subarray(1+NONCE,1+NONCE+WRAPPED))}catch{throw new Invalid('key')}
  let plain
  try{plain=unbox(data,raw.subarray(1+NONCE+WRAPPED,1+NONCE+WRAPPED+NONCE),aadData(userId,grantId,scope),raw.subarray(1+NONCE+WRAPPED+NONCE))}
  catch{data.fill(0);throw new Invalid('ciphertext')}
  data.fill(0)
  try{return grantShape(JSON.parse(plain.toString('utf8')))}catch(error){throw error instanceof Invalid?error:new Invalid('grant')}
}

export function store({query,env=process.env,ids=randomBytes}={}){
  const key=kmsKey(env)
  if(!key)throw new Invalid('SPOOL_CLOUD_KMS_KEY')
  const put=async(userId,{scope,secret,hosts}={})=>{
    if(!fields({userId,grantId:'gr_x',scope}))throw new Invalid('fields')
    const grantId='gr_'+ids(12).toString('hex')
    const ciphertext=seal(key,{userId,grantId,scope,grant:grantShape({secret,hosts})})
    await query('insert into grants (user_id, grant_id, ciphertext, scope) values ($1, $2, $3, $4)',[userId,grantId,ciphertext,scope])
    return {grant_id:grantId,scope}
  }
  const list=async(userId)=>{
    if(typeof userId!=='string'||!id.test(userId))throw new Invalid('user_id')
    // grant_id and scope only: a dashboard row never carries a secret.
    const {rows}=await query('select grant_id, scope from grants where user_id = $1 order by grant_id',[userId])
    return rows.map(row=>({grant_id:row.grant_id,scope:row.scope}))
  }
  const revoke=async(userId,grantId)=>{
    if(typeof userId!=='string'||!id.test(userId)||typeof grantId!=='string'||!id.test(grantId))throw new Invalid('grant')
    const {rowCount}=await query('delete from grants where user_id = $1 and grant_id = $2',[userId,grantId])
    return {revoked:rowCount===1}
  }
  const unwrap=async(userId,grantId)=>{
    if(typeof userId!=='string'||!id.test(userId)||typeof grantId!=='string'||!id.test(grantId))throw new Invalid('grant')
    const {rows}=await query('select ciphertext, scope from grants where user_id = $1 and grant_id = $2',[userId,grantId])
    if(rows.length!==1)throw new Invalid('grant')
    return open(key,{userId,grantId,scope:rows[0].scope,ciphertext:rows[0].ciphertext})
  }
  return {put,list,revoke,unwrap}
}

// Vercel publishes this file. Until a request can name a signed-in user and a
// database, the route answers and stores nothing.
export async function handler() {
  return new Response(JSON.stringify({error: 'unavailable'}), {
    status: 503,
    headers: {'content-type': 'application/json; charset=utf-8', 'cache-control': 'no-store'},
  })
}

export const GET = handler
export const POST = handler
