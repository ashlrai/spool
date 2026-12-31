import test from 'node:test'
import assert from 'node:assert/strict'
import {setImmediate as turn} from 'node:timers/promises'
import {handler as account} from '../account.mjs'
import {sessionCookie, sha256} from '../../lib/cloud.mjs'
import {memoryStore} from '../../lib/store.mjs'

const origin = 'https://spoolsf.com'
const env = {SESSION_SECRET: 'session-test-secret-aaaaaaaaaaaaaaaa'}
const quotas = {factories: 3, runs: 5, seats: 2}
const pricing = {defaultPlan: 'cloud', plans: [{id: 'cloud', name: 'Cloud', quotas}]}

async function signedIn() {
  const store = memoryStore()
  const token = 'sessioncookievaluefortest'
  await store.upsertUser({user_id: 'usr_test', github_id: '1', login: 'octocat', name: 'The Octocat'})
  await store.createSession({
    session_hash: sha256(token), user_id: 'usr_test', expires_at: Math.floor(Date.now() / 1000) + 3600,
  })
  await store.saveEntitlement({user_id: 'usr_test', plan: 'cloud', status: 'active'})
  await store.addFactory({user_id: 'usr_test', factory_id: 'one', pool_sha256: 'abc'})
  const get = () => account({env, store, pricing})(new Request(origin + '/api/account', {
    headers: {origin, cookie: `${sessionCookie}=${token}`},
  }))
  return {store, get}
}

test('the factories and the entitlement are read together, and the entitlement once', async () => {
  const {store, get} = await signedIn()
  let release
  const gate = new Promise(resolve => { release = resolve })
  const started = []
  for (const name of ['entitlement', 'factories']) {
    const read = store[name].bind(store)
    store[name] = async id => {
      started.push(name)
      await gate
      return read(id)
    }
  }
  const answer = get()
  for (let n = 0; n < 20 && started.length < 2; n++) await turn()
  assert.deepEqual([...started].sort(), ['entitlement', 'factories'])
  release()
  const response = await answer
  assert.equal(response.status, 200)
  const body = await response.json()
  assert.equal(started.filter(name => name === 'entitlement').length, 1)
  assert.equal(body.plan.id, 'cloud')
  assert.equal(body.plan.status, 'active')
  assert.deepEqual(body.factories, [{id: 'one', name: 'one'}])
  assert.deepEqual(body.billing_notices, [])
  assert.deepEqual(Object.keys(body.quotas), Object.keys(quotas))
  assert.deepEqual(body.quotas.factories, {ok: true, reason: null, limit: 3, used: 1})
  assert.deepEqual(body.quotas.seats, {ok: true, reason: null, limit: 2, used: 0})
})

test('quota checks start together and keep the order of their names', async () => {
  const {store, get} = await signedIn()
  const waiting = []
  store.usage = (id, name) => new Promise(resolve => waiting.push([name, resolve]))
  const answer = get()
  for (let n = 0; n < 20 && waiting.length < 3; n++) await turn()
  assert.deepEqual(waiting.map(([name]) => name), Object.keys(quotas))
  for (const [, resolve] of waiting.reverse()) resolve(0)
  const body = await (await answer).json()
  assert.deepEqual(Object.keys(body.quotas), Object.keys(quotas))
})

test('a read that fails still fails the whole request', async () => {
  for (const name of ['entitlement', 'factories', 'usage']) {
    const {store, get} = await signedIn()
    store[name] = async () => { throw new Error(name + ' is down') }
    await assert.rejects(get(), new RegExp(name + ' is down'))
  }
})
