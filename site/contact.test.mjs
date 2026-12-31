import test from 'node:test'
import assert from 'node:assert/strict'
import {createHmac as expectedHmac} from 'node:crypto'
import {readFileSync} from 'node:fs'
import {handler as createHandler} from './api/contact.mjs'
const endpoint='https://spoolsf.com/api/contact'
const base={email:' CaseSensitive@Example.COM ',name:' Ada ',team:' ',message:' Hello ',idempotencyKey:'123e4567-e89b-42d3-a456-426614174000',website:''}
const environment={VERCEL:'1',VERCEL_ENV:'production',SPOOL_CONTACT_BRIDGE_SECRET:'bridge-test-secret-aaaaaaaaaaaaaaaa',SPOOL_CONTACT_IP_HMAC_SECRET:'digest-test-key-bbbbbbbbbbbbbbbbbbbb'}
const durable={success:true,stored:true,submissionId:'CNT-1234ABCD',notified:false,replayed:false}
function req({body=base,headers={},method='POST',url=endpoint,stream}={}){
  return new Request(url,{method,headers:{origin:'https://spoolsf.com','content-type':'application/json','x-vercel-forwarded-for':'203.0.113.2',...headers},
    ...(method==='GET'?{}:{body:stream??JSON.stringify(body),...(stream?{duplex:'half'}:{})})})
}
function mock(reply=()=>Response.json(durable,{status:201}),env=environment){
  const calls=[]
  const run=createHandler({env,timeoutMs:30,fetcher:async (...args)=>{calls.push(args);return await reply(...args)}})
  return {calls,run}
}
async function status(run,request,wanted){
  const out=await run(request)
  assert.equal(out.status,wanted)
  assert.equal(out.headers.get('cache-control'),'no-store')
  assert.equal(out.headers.get('vercel-cdn-cache-control'),'no-store')
  return out
}
test('fixed authenticated upstream, minimal normalized body, durable result',async()=>{
  const {calls,run}=mock()
  const out=await status(run,req({headers:{authorization:'client-token',cookie:'client-cookie','x-forwarded-for':'1.2.3.4','x-arbitrary':'bad'}}),201)
  assert.deepEqual(await out.json(),durable)
  assert.equal(calls.length,1)
  const [url,options]=calls[0]
  assert.equal(url,'https://ashlr.ai/api/internal/spool-contact')
  assert.deepEqual(options.headers,{'Content-Type':'application/json',Authorization:'Bearer '+environment.SPOOL_CONTACT_BRIDGE_SECRET})
  assert.equal(options.redirect,'error')
  assert.equal(options.method,'POST')
  const sent=JSON.parse(options.body)
  assert.deepEqual(Object.keys(sent).sort(),['clientIpDigest','email','idempotencyKey','message','name'])
  assert.equal(sent.email,'CaseSensitive@example.com')
  assert.equal(sent.name,'Ada')
  assert.equal(sent.message,'Hello')
  assert.equal(sent.idempotencyKey,base.idempotencyKey)
  assert.match(sent.clientIpDigest,/^[a-f0-9]{64}$/)
  assert.ok(!options.body.includes('203.0.113.2')&&!options.body.includes('client-token')&&!options.body.includes(environment.SPOOL_CONTACT_IP_HMAC_SECRET))
  assert.equal(sent.clientIpDigest,expectedHmac('sha256',environment.SPOOL_CONTACT_IP_HMAC_SECRET).update('spool-contact-ip-v1\0'+'203.0.113.2').digest('hex'))
})
test('same browser idempotency key reaches upstream again with honest replay receipt',async()=>{
  let n=0
  const {calls,run}=mock(()=>++n===1?Response.json(durable,{status:201}):Response.json({...durable,replayed:true,notified:true},{status:200}))
  await status(run,req(),201)
  const repeated=await status(run,req({headers:{'x-vercel-forwarded-for':'203.0.113.3'}}),200)
  assert.deepEqual(await repeated.json(),{...durable,replayed:true,notified:true})
  const {clientIpDigest:firstIp,...first}=JSON.parse(calls[0][1].body)
  const {clientIpDigest:secondIp,...second}=JSON.parse(calls[1][1].body)
  assert.notEqual(firstIp,secondIp)
  assert.deepEqual(first,second)
})
test('reject method, URL, query, origin, content type, and payload fields before forwarding',async()=>{
  const {calls,run}=mock()
  for(const [request,wanted] of [
    [req({method:'GET'}),405],[req({url:'https://www.spoolsf.com/api/contact'}),404],
    [req({url:endpoint+'?x=1'}),404],[req({url:endpoint+'?'}),404],
    [req({headers:{origin:'https://evil.invalid'}}),403],[req({headers:{origin:'null'}}),403],
    [req({headers:{'content-type':'text/plain'}}),415],
    [req({body:{...base,clientIpDigest:'a'.repeat(64)}}),400],
    [req({body:{...base,url:'https://example.invalid'}}),400],
    [req({body:{...base,email:'bad'}}),400],[req({body:{...base,message:'x'.repeat(601)}}),400],
    [req({body:{...base,website:'spam'}}),400],[req({body:{...base,idempotencyKey:'wrong'}}),400],
    [req({body:{...base,name:1}}),400],[req({body:{...base,team:'x'.repeat(101)}}),400],
    [req({body:[]}),400],[req({body:{...base,message:' '}}),400]
  ])await status(run,request,wanted)
  const noOrigin=req();noOrigin.headers.delete('origin');await status(run,noOrigin,403)
  assert.equal(calls.length,0)
})
test('stream cap rejects oversized and malformed UTF-8, never forwards',async()=>{
  const {calls,run}=mock()
  await status(run,req({headers:{'content-length':'8193'}}),413)
  const stream=new ReadableStream({start(c){c.enqueue(new TextEncoder().encode('x'.repeat(8193)));c.close()}})
  await status(run,req({stream}),413)
  const malformed=new ReadableStream({start(c){c.enqueue(Uint8Array.of(0xff));c.close()}})
  await status(run,req({stream:malformed}),400)
  assert.equal(calls.length,0)
})
test('missing production, independent secrets or trusted IP fails closed',async()=>{
  for(const env of [{...environment,VERCEL:'0'},{...environment,VERCEL_ENV:'preview'},
    {...environment,SPOOL_CONTACT_BRIDGE_SECRET:undefined},{...environment,SPOOL_CONTACT_IP_HMAC_SECRET:undefined},
    {...environment,SPOOL_CONTACT_IP_HMAC_SECRET:environment.SPOOL_CONTACT_BRIDGE_SECRET}]){
    const {calls,run}=mock(undefined,env);await status(run,req(),503);assert.equal(calls.length,0)
  }
  const {calls,run}=mock()
  for(const value of ['','203.0.113.2, 198.51.100.1','not-an-ip'])await status(run,req({headers:{'x-vercel-forwarded-for':value,'x-forwarded-for':'203.0.113.2'}}),503)
  const missing=req({headers:{'x-forwarded-for':'203.0.113.2'}});missing.headers.delete('x-vercel-forwarded-for')
  await status(run,missing,503)
  assert.equal(calls.length,0)
})
test('canonical IPv6 variant yields same keyed digest; different IP differs',async()=>{
  const {calls,run}=mock()
  for(const ip of ['2001:db8:0:0:0:0:0:1','2001:db8::1','2001:db8::2','::ffff:203.0.113.2','203.0.113.2'])
    await status(run,req({headers:{'x-vercel-forwarded-for':ip}}),201)
  const digest=n=>JSON.parse(calls[n][1].body).clientIpDigest
  assert.equal(digest(0),digest(1));assert.notEqual(digest(1),digest(2));assert.equal(digest(3),digest(4))
})
test('generic upstream failures, strict durable receipt and bounded Retry-After',async()=>{
  const cases=[
    [()=>Response.json({error:'private upstream detail'},{status:409}),409,null],
    [()=>Response.json({error:'private upstream detail'},{status:429,headers:{'Retry-After':'60'}}),429,'60'],
    [()=>Response.json({error:'private upstream detail'},{status:429,headers:{'Retry-After':'999999'}}),429,null],
    [()=>new Response(null,{status:302,headers:{location:'https://other.invalid'}}),503,null],
    [()=>Response.json(durable,{status:202}),503,null],
    [()=>Response.json({...durable,stored:false},{status:201}),503,null],
    [()=>Response.json({...durable,submissionId:'private upstream detail'},{status:201}),503,null],
    [()=>Response.json({...durable,notified:'true'},{status:201}),503,null],
    [()=>Response.json({...durable,replayed:true},{status:201}),503,null],
    [()=>Response.json({...durable,extra:'private upstream detail'},{status:201}),503,null],
    [()=>new Response('private upstream detail',{status:201}),503,null],
    [()=>Response.json({error:'private upstream detail'},{status:500}),503,null],
    [()=>{throw new Error('private upstream detail')},503,null]
  ]
  for(const [reply,wanted,retry] of cases){
    const {calls,run}=mock(reply);const out=await status(run,req(),wanted)
    assert.equal(out.headers.get('retry-after'),retry)
    assert.ok(!(await out.text()).includes('private upstream detail'))
    assert.equal(calls.length,1)
  }
})
test('hard timeout covers fetch, upstream body and request body',async()=>{
  const hang=()=>new Promise(()=>{})
  let upstreamCancelled=false,requestCancelled=false
  const stalledUpstream=()=>new Response(new ReadableStream({pull(){return hang()},cancel(){upstreamCancelled=true}}),{status:201,headers:{'content-type':'application/json'}})
  for(const reply of [hang,stalledUpstream]){
    const {calls,run}=mock(reply);await status(run,req(),503)
    assert.equal(calls.length,1)
    assert.equal(calls[0][1].signal.aborted,true)
  }
  assert.equal(upstreamCancelled,true)
  const {calls,run}=mock()
  await status(run,req({stream:new ReadableStream({pull(){return hang()},cancel(){requestCancelled=true}})}),400)
  assert.equal(requestCancelled,true)
  assert.equal(calls.length,0)
})

test('the form says what is wrong with an inquiry that was not taken',async()=>{
  const nodes=new Map()
  const node=id=>nodes.get(id)??nodes.set(id,{value:'',on:{},addEventListener(what,act){this.on[what]=act},setCustomValidity(){},reportValidity:()=>true,reset(){this.cleared=true},querySelector:inner=>node(inner)}).get(id)
  const {calls,run}=mock()
  let answer=request=>run(request)
  new Function('document','location','fetch',readFileSync(new URL('contact.js',import.meta.url),'utf8'))({querySelector:id=>node(id)},{search:''},
    (path,init)=>answer(new Request('https://spoolsf.com'+path,{...init,signal:undefined,headers:{...init.headers,origin:'https://spoolsf.com','x-vercel-forwarded-for':'203.0.113.2'}})))
  const send=async email=>{
    node('#enterprise-email').value=email;node('#enterprise-message').value='Hello'
    await node('#enterprise-form').on.submit({preventDefault(){}})
    return node('#enterprise-status').textContent
  }
  // A browser takes an address without a dot, and the site does not.
  assert.match(await send('ann@gmail'),/^This was not taken\. Look at your email address.*Nothing was saved\.$/)
  assert.equal(calls.length,0)
  answer=async()=>Response.json({error:'Please wait before retrying.'},{status:429})
  assert.match(await send('ann@example.com'),/^You have sent several inquiries just now\. Your text is still here\./)
  assert.ok(!node('#enterprise-form').cleared)
  // Whether it arrived is open only while nobody has said so.
  answer=async()=>new Response('{}',{status:502})
  assert.doesNotMatch(await send('ann@example.com'),/Nothing was saved|several inquiries/)
  answer=request=>run(request)
  assert.match(await send('ann@example.com'),/CNT-1234ABCD/)
})
