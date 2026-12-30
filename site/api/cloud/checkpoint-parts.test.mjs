import test from 'node:test'
import assert from 'node:assert/strict'
import {sha256} from '../../lib/cloud.mjs'
import {memoryStore} from '../../lib/store.mjs'
import {GET, POST} from './checkpoint.mjs'
import {useStore} from './state.mjs'

const user_id = 'usr_test'
const factory_id = 'fac_1'
const url = 'https://example.test/api/cloud/checkpoint'
const headers = {authorization: 'Bearer test-device', 'content-type': 'application/json'}

async function ready() {
  const store = useStore(memoryStore())
  await store.upsertUser({user_id, github_id: '1'})
  await store.saveInstallation({user_id, installation_id: 'test', token_hash: sha256('test-device')})
  await store.addFactory({user_id, factory_id, pool_sha256: 'abc'})
  return store
}

function post(parts, search = '') {
  return POST(new Request(url + search, {
    method: 'POST', headers, body: JSON.stringify({factory_id, ...parts}),
  }))
}

function get(search = '', extra = {}) {
  return GET(new Request(`${url}?factory_id=${factory_id}${search}`, {
    headers: {...headers, ...extra},
  }))
}

test('a view can ask for only the parts it needs', async () => {
  await ready()
  const jobs = [{id: 'j1'}]
  const receipts = [{id: 'rc1'}]
  const runs = [{id: 'r1'}]
  const stored = {factory_id, jobs, receipts, runs}
  const posted = await post({jobs, receipts, runs})
  assert.equal(posted.status, 200)
  const fullTag = posted.headers.get('etag')

  const picked = await get('&parts=jobs')
  assert.equal(picked.status, 200)
  assert.deepEqual(await picked.json(), {factory_id, jobs})
  const tag = picked.headers.get('etag')
  assert.equal(tag, `"${sha256(JSON.stringify({factory_id, jobs}))}"`)
  assert.notEqual(tag, fullTag)

  const same = await get('&parts=jobs', {'if-none-match': tag})
  assert.equal(same.status, 304)
  assert.equal(await same.text(), '')
  assert.equal(same.headers.get('etag'), tag)

  const other = await get('&parts=runs', {'if-none-match': tag})
  assert.equal(other.status, 200)
  assert.deepEqual(await other.json(), {factory_id, runs})

  const version = sha256(JSON.stringify(stored))
  for (const bad of ['&parts=', '&parts=unknown', `&parts=jobs&since=${version}`]) {
    const response = await get(bad)
    assert.equal(response.status, 400, bad)
    assert.deepEqual(await response.json(), {error: 'parts'})
  }

  const whole = await get()
  assert.equal(whole.status, 200)
  assert.equal(whole.headers.get('etag'), fullTag)
  assert.deepEqual(await whole.json(), stored)
})

test('duplicates are ignored and an empty entry is refused', async () => {
  await ready()
  const jobs = [{id: 'j1'}]
  const runs = [{id: 'r1'}]
  await post({jobs, runs})
  const once = await get('&parts=jobs')
  const twice = await get('&parts=jobs,jobs')
  assert.equal(twice.status, 200)
  assert.equal(twice.headers.get('etag'), once.headers.get('etag'))
  assert.deepEqual(await twice.json(), {factory_id, jobs})
  for (const bad of ['&parts=jobs,', '&parts=,jobs', '&parts=factory_id']) {
    const response = await get(bad)
    assert.equal(response.status, 400, bad)
    assert.deepEqual(await response.json(), {error: 'parts'})
  }
})
