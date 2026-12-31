import test from 'node:test'
import assert from 'node:assert/strict'
import {mkdtempSync,readdirSync,readFileSync,rmSync,writeFileSync} from 'node:fs'
import {tmpdir} from 'node:os'
import {join} from 'node:path'
import {grantShape,Invalid,kmsKey,open,seal,store} from './grants.mjs'

// A made-up key. The real one never enters a test, a repo or a log.
const KEY=Buffer.alloc(32,7)
const OTHER=Buffer.alloc(32,9)
const env={SPOOL_CLOUD_KMS_KEY:KEY.toString('base64')}
const user={userId:'usr_rowan',grantId:'gr_0123456789abcdef01234567',scope:'token'}
const grant={secret:'sk-made-up-not-real',hosts:['API.Example.com','model.example.org:8443']}
// Sealed by adapters/cloud_grant.py over the same envelope, to pin the format.
const PYTHON_MADE='Ac4Zav6jjjbqZJGJi8CLGt3Yo2oDFKMbjUqd4ltufvrh4cR9L137ecB89zwCS8WKiLFvLqI3QbbmTCwuaLOnGWWEqQ64A6RBcgb1Ou7YICvHGZyethxhumARCSKkwlcVYa6efAyLFWJbYLcpehG7IKI6OJ0ZOfm96c7VYldnjxERk+I69cSKSBD96MNU'
const pythonUser={userId:'usr_test',grantId:'gr_abc',scope:'token'}

function db(dir){
  const read=()=>readdirSync(dir).map(name=>JSON.parse(readFileSync(join(dir,name),'utf8')))
  return async(text,params)=>{
    if(text.startsWith('insert')){
      const [user_id,grant_id,ciphertext,scope]=params
      writeFileSync(join(dir,`${user_id}-${grant_id}.json`),JSON.stringify({user_id,grant_id,ciphertext,scope}))
      return {rows:[],rowCount:1}
    }
    if(text.startsWith('select grant_id')){
      const rows=read().filter(row=>row.user_id===params[0]).map(({grant_id,scope})=>({grant_id,scope}))
      return {rows:rows.sort((a,b)=>a.grant_id<b.grant_id?-1:1),rowCount:rows.length}
    }
    if(text.startsWith('select ciphertext')){
      const rows=read().filter(row=>row.user_id===params[0]&&row.grant_id===params[1]).map(({ciphertext,scope})=>({ciphertext,scope}))
      return {rows,rowCount:rows.length}
    }
    if(text.startsWith('delete')){
      const hits=read().filter(row=>row.user_id===params[0]&&row.grant_id===params[1])
      for(const row of hits)rmSync(join(dir,`${row.user_id}-${row.grant_id}.json`))
      return {rows:[],rowCount:hits.length}
    }
    throw new Error('unexpected sql')
  }
}

test('sealed grant opens only with the key, the user, the id and the scope it was made for',()=>{
  const ciphertext=seal(KEY,{...user,grant})
  assert.deepEqual(open(KEY,{...user,ciphertext}),{hosts:['api.example.com','model.example.org:8443'],secret:grant.secret})
  const raw=Buffer.from(ciphertext,'base64')
  assert.equal(raw[0],1)
  assert.equal(raw.length,1+12+48+12+JSON.stringify({hosts:['api.example.com','model.example.org:8443'],secret:grant.secret}).length+16)
  const flip=at=>Buffer.concat([raw.subarray(0,at),Buffer.from([raw[at]^1]),raw.subarray(at+1)]).toString('base64')
  for(const changed of [
    {key:OTHER},
    {userId:'usr_other'},
    {grantId:'gr_other'},
    {scope:'oauth'},
    {ciphertext:raw.subarray(0,-1).toString('base64')},
    {ciphertext:flip(30)}, // inside the wrapped data key
    {ciphertext:flip(80)}, // inside the sealed grant
    {ciphertext:flip(raw.length-1)}, // inside the tag
    {ciphertext:'not-base64!!!'},
  ])assert.throws(()=>open(changed.key??KEY,{...user,...changed,ciphertext:changed.ciphertext??ciphertext}),Invalid)
})

test('ciphertext at rest carries no part of the secret',()=>{
  const ciphertext=seal(KEY,{...user,grant})
  const raw=Buffer.from(ciphertext,'base64')
  for(const form of [grant.secret,Buffer.from(grant.secret).toString('hex'),Buffer.from(grant.secret).toString('base64'),'sk-made-up']){
    assert.ok(!ciphertext.includes(form))
    assert.ok(!raw.includes(Buffer.from(form)))
  }
  // Two seals of the same grant share no bytes beyond the version byte.
  const again=Buffer.from(seal(KEY,{...user,grant}),'base64')
  assert.notDeepEqual(again,raw)
  assert.equal(again[0],raw[0])
})

test('the python runtime and this store read each other',()=>{
  assert.deepEqual(open(KEY,{...pythonUser,ciphertext:PYTHON_MADE}),{hosts:['api.example.com'],secret:'sk-test-123'})
})

test('key parsing accepts only a base64 32-byte key',()=>{
  assert.deepEqual(kmsKey(env),KEY)
  for(const bad of [{},{SPOOL_CLOUD_KMS_KEY:''},{SPOOL_CLOUD_KMS_KEY:'short'},{SPOOL_CLOUD_KMS_KEY:Buffer.alloc(31).toString('base64')},{SPOOL_CLOUD_KMS_KEY:'!!!'},{SPOOL_CLOUD_KMS_KEY:KEY.toString('base64')+' '}])assert.equal(kmsKey(bad),null)
  assert.throws(()=>store({query:async()=>{throw new Error('never')}}),Invalid)
})

test('a store keeps rows per user and answers carry no secret',async()=>{
  const dir=mkdtempSync(join(tmpdir(),'spool-grants-'))
  try{
    const grants=store({query:db(dir),env})
    const made=await grants.put('usr_rowan',{scope:'token',secret:grant.secret,hosts:grant.hosts})
    assert.match(made.grant_id,/^gr_[0-9a-f]{24}$/)
    assert.deepEqual(made,{grant_id:made.grant_id,scope:'token'})
    const listed=await grants.list('usr_rowan')
    assert.deepEqual(listed,[{grant_id:made.grant_id,scope:'token'}])
    const whole=JSON.stringify({made,listed})
    for(const leaked of [grant.secret,'api.example.com',env.SPOOL_CLOUD_KMS_KEY,Buffer.from(env.SPOOL_CLOUD_KMS_KEY,'base64').toString('hex')])assert.ok(!whole.includes(leaked),leaked)
    // The disk copy is ciphertext only.
    for(const name of readdirSync(dir)){
      const disk=readFileSync(join(dir,name),'utf8')
      assert.ok(!disk.includes(grant.secret)&&!disk.includes('api.example.com'))
      assert.match(JSON.parse(disk).ciphertext,/^[A-Za-z0-9+/]+={0,2}$/)
    }
    assert.deepEqual(await grants.unwrap('usr_rowan',made.grant_id),{hosts:['api.example.com','model.example.org:8443'],secret:grant.secret})
    // Another user sees no row and cannot open it.
    assert.deepEqual(await grants.list('usr_other'),[])
    await assert.rejects(()=>grants.unwrap('usr_other',made.grant_id),Invalid)
    // Revoke drops it for everyone.
    assert.deepEqual(await grants.revoke('usr_other',made.grant_id),{revoked:false})
    assert.deepEqual(await grants.revoke('usr_rowan',made.grant_id),{revoked:true})
    assert.deepEqual(await grants.list('usr_rowan'),[])
    await assert.rejects(()=>grants.unwrap('usr_rowan',made.grant_id),Invalid)
  }finally{rmSync(dir,{recursive:true,force:true})}
})

test('grant and call shapes refuse junk before any key work',async()=>{
  const grants=store({query:db(mkdtempSync(join(tmpdir(),'spool-grants-'))),env})
  for(const bad of [
    {...grant,secret:''},{...grant,secret:1},{...grant,secret:'x'.repeat(8193)},
    {...grant,hosts:[]},{...grant,hosts:['bad host']},{...grant,hosts:['a'.repeat(261)]},
    {...grant,hosts:Array(33).fill('ok.example.com')},{...grant,extra:1},
  ])assert.throws(()=>grantShape(bad),Invalid)
  await assert.rejects(()=>grants.put('no user',{scope:'token',secret:'x',hosts:['ok.example.com']}),Invalid)
  await assert.rejects(()=>grants.put('usr_rowan',{scope:'bad|scope',secret:'x',hosts:['ok.example.com']}),Invalid)
  await assert.rejects(()=>grants.revoke('usr_rowan','../etc'),Invalid)
  await assert.rejects(()=>grants.unwrap('usr_rowan',''),Invalid)
})
