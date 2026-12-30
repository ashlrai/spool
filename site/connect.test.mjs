import test from 'node:test'
import assert from 'node:assert/strict'
import { POST as connect } from './api/cloud/connect.mjs'
import { GET as resources } from './api/cloud/resources.mjs'
import { putSession, resetStore } from './connect.mjs'

const user = {
  id: 'usr_test',
  github_id: 1,
  login: 'octocat',
  name: 'The Octocat',
}

function signed(path, { method = 'GET', body } = {}) {
  return new Request(`https://spoolsf.com${path}`, {
    method,
    headers: {
      cookie: 'spool_session=sess_test',
      'content-type': 'application/json',
    },
    ...(body ? { body: JSON.stringify(body) } : {}),
  })
}

test('connect stores a token and never echoes it', async () => {
  resetStore()
  putSession('sess_test', user)
  const token = 'tok_secret_value_never_echo'
  const out = await connect(signed('/api/cloud/connect', {
    method: 'POST',
    body: { provider: 'claude', token, name: 'Claude plan', kind: 'plan' },
  }))
  assert.equal(out.status, 200)
  const text = await out.text()
  assert.equal(text.includes(token), false)
  const body = JSON.parse(text)
  assert.equal(body.stored, true)
  assert.equal(body.provider, 'claude')
  assert.equal('token' in body, false)
})

test('the resource dashboard JSON has no secret values', async () => {
  resetStore()
  putSession('sess_test', user)
  const token = 'tok_secret_value_never_echo'
  await connect(signed('/api/cloud/connect', {
    method: 'POST',
    body: { provider: 'codex', token, name: 'Codex plan', kind: 'plan' },
  }))
  const out = await resources(signed('/api/cloud/resources'))
  assert.equal(out.status, 200)
  const text = await out.text()
  assert.equal(text.includes(token), false)
  assert.equal(text.includes('token'), false)
  const body = JSON.parse(text)
  assert.equal(body.resources.length, 1)
  assert.equal(body.resources[0].provider, 'codex')
  assert.equal(body.resources[0].name, 'Codex plan')
})

test('connect and resources refuse a signed-out caller', async () => {
  resetStore()
  const connectOut = await connect(new Request('https://spoolsf.com/api/cloud/connect', {
    method: 'POST',
    headers: { 'content-type': 'application/json' },
    body: JSON.stringify({ provider: 'claude', token: 'tok_secret_value_never_echo' }),
  }))
  assert.equal(connectOut.status, 401)
  const resourcesOut = await resources(new Request('https://spoolsf.com/api/cloud/resources'))
  assert.equal(resourcesOut.status, 401)
})
