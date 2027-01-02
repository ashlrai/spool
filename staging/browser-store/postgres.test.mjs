import test from 'node:test'
import assert from 'node:assert/strict'
import { first, origin, account, start, callback, session, signout, pair } from '../fixture.mjs'
import { browserStore } from '../store.mjs'
import { previewStore } from './postgres.mjs'
import { rig, scope, owner, token, state, invitationId } from './fixture.mjs'

const ms = first * 1000, minute = Math.floor(ms / 60000) * 60000
const bucket = 'auth-github:192.0.2.1'
const post = (headers, csrf, from = origin) => ({
  method: 'POST', headers: { ...headers, origin: from, 'content-type': 'application/json' },
  body: JSON.stringify({ csrf }),
})

test('only the explicitly enabled ten-method store passes the existing facade', async t => {
  const { options, store, statements } = rig(t)
  for (const bad of [undefined, {}, { ...options, enabled: false }, { ...options, enabled: 1 },
    { ...options, query: {} }, { ...options, invitationId: '' }, { ...options, connection: 'unused' },
    { ...options, scope: { ...scope, extra: true } }, { ...options, scope: { ...scope, githubId: '042' } },
    { ...options, scope: { ...scope, origin: 'https://spoolsf.com' } },
    { ...options, scope: { ...scope, origin: origin + '/' } }]) assert.equal(previewStore(bad), null)
  assert.equal(statements.length, 0)
  assert.ok(Object.isFrozen(store))
  const facade = browserStore(store, scope, () => true)
  assert.ok(facade)
  await Promise.all([facade.ready(), facade.ready()])
  assert.equal(statements.length, 1)
  assert.doesNotMatch(statements[0].text, /\b(?:INSERT INTO|UPDATE .* SET|DELETE FROM)\b/i)
  options.scope.githubId = '43'
  assert.equal(await store.ready(scope), true)
  for (const diff of [{ githubId: '43' }, { projectId: 'different' }, { origin: origin + '/' },
    { until: scope.until + 1 }, { extra: null }]) assert.equal(await store.ready({ ...scope, ...diff }), false)
  assert.equal(statements.length, 2)
})

test('each statement checks its own role, invitation, generation and database time', async t => {
  const f = rig(t)
  assert.equal(await f.store.ready(scope), true)
  for (const change of [
    "UPDATE pg_catalog.pg_roles SET session_user = 'different'",
    "UPDATE pg_catalog.pg_roles SET current_user = 'different'",
    ...['rolsuper', 'rolinherit', 'rolcreatedb', 'rolcreaterole', 'rolreplication', 'rolbypassrls']
      .map(flag => 'UPDATE pg_catalog.pg_roles SET ' + flag + '=1'),
    'UPDATE pg_catalog.pg_roles SET rolcanlogin=0',
    'INSERT INTO pg_catalog.pg_auth_members VALUES (7)',
    "INSERT INTO pg_catalog.pg_shdepend VALUES ('pg_catalog.pg_authid',7,'o')",
    "UPDATE spool_browser.invitation SET project_id='other'",
    "UPDATE spool_browser.invitation SET origin='https://other.example.invalid'",
    "UPDATE spool_browser.invitation SET github_id='43'",
    'UPDATE spool_browser.invitation SET until_at=until_at+1',
    'UPDATE spool_browser.invitation SET revoked_at=1',
  ]) {
    f.db.exec('SAVEPOINT check_role')
    f.db.exec(change)
    assert.equal(await f.store.ready(scope), false, change)
    await assert.rejects(f.store.saveOauth(state))
    f.db.exec('ROLLBACK TO check_role; RELEASE check_role')
  }
  for (const right of ['database', 'schema', 'table', 'any_column']) {
    f.rights.add(right)
    assert.equal(await f.store.ready(scope), false)
    f.rights.clear()
  }
  const other = previewStore({ ...f.options, invitationId: 'b'.repeat(32) })
  assert.equal(await other.ready(scope), false)
  f.time.ms = scope.until * 1000
  assert.equal(await f.store.ready(scope), false)
  await assert.rejects(f.store.upsertUser(owner))
  assert.equal(f.db.prepare('SELECT count(*) n FROM spool_browser.oauth_states').get().n, 0)
})

test('one-use state, exact return page, no accidental renewal or raw state', async t => {
  const { store, db, statements, time } = rig(t)
  await store.saveOauth(state)
  await assert.rejects(store.saveOauth({ ...state, verifier: 'z'.repeat(43) }))
  assert.ok(!JSON.stringify(statements).includes(state.state))
  const both = await Promise.all([store.takeOauth(state.state, ms), store.takeOauth(state.state, ms)])
  assert.deepEqual(both.filter(Boolean), [state])
  assert.equal(await store.takeOauth(state.state, ms), null)
  for (const change of [{ next: '/pricing' }, { expires_at: first }, { expires_at: scope.until + 1 },
    { verifier: '' }, { state: 'wrong' }, { other: true }]) await assert.rejects(store.saveOauth({ ...state, ...change }))
  await store.saveOauth(state)
  time.ms += 60000
  assert.equal(await store.takeOauth(state.state, ms), null)
  assert.equal(db.prepare('SELECT count(*) n FROM spool_browser.sessions').get().n, 0)
})

test('upserts pin one Spool ID to the invited decimal identity and never interpolate profile values', async t => {
  const { store, statements } = rig(t)
  assert.equal(await store.userByGithub('43'), null)
  await assert.rejects(store.upsertUser({ ...owner, github_id: 42 }))
  await assert.rejects(store.upsertUser({ ...owner, github_id: '43' }))
  assert.deepEqual(await store.upsertUser(owner), owner)
  const incoming = { ...owner, login: 'renamed', name: "O'Example", user_id: 'usr_' + 'b'.repeat(22) }
  const kept = { ...incoming, user_id: owner.user_id }
  assert.deepEqual(await store.upsertUser(incoming), kept)
  assert.deepEqual(await store.userByGithub('42'), kept)
  assert.deepEqual(await store.userById(owner.user_id), kept)
  assert.equal(await store.userById(incoming.user_id), null)
  assert.ok(statements.every(({ text }) => !text.includes(incoming.name)))
})

test('a session needs the exact owner and hash, expires exclusively and remains deletable after withdrawal', async t => {
  const { store, time, db, options, clock } = rig(t)
  await assert.rejects(store.createSession(token))
  await store.upsertUser(owner)
  for (const bad of [{ user_id: 'usr_' + 'v'.repeat(22) }, { session_hash: 'token' },
    { expires_at: first }, { expires_at: scope.until + 1 }, { csrf: 'never' }]) {
    await assert.rejects(store.createSession({ ...token, ...bad }))
  }
  await store.createSession(token)
  await assert.rejects(store.createSession(token))
  assert.deepEqual(await store.sessionByHash(token.session_hash, ms + 59999), token)
  assert.equal(await store.sessionByHash(token.session_hash, ms + 60000), null)
  assert.equal(await store.sessionByHash('d'.repeat(64), ms), null)
  const other = previewStore({ ...options, invitationId: 'b'.repeat(32) })
  await assert.rejects(other.deleteSession(token.session_hash))
  assert.deepEqual(await store.sessionByHash(token.session_hash, ms), token)
  db.exec('UPDATE spool_browser.invitation SET revoked_at=1')
  assert.equal(await store.sessionByHash(token.session_hash, ms), null)
  assert.equal(await store.userById(owner.user_id), null)
  clock.ms = time.ms = scope.until * 1000
  await store.deleteSession(token.session_hash)
  await store.deleteSession(token.session_hash)
  assert.equal(db.prepare('SELECT count(*) n FROM spool_browser.sessions').get().n, 0)
})

test('actual preview callback, owner checks, request CSRF and browser-local revocation', async t => {
  const f = rig(t), finish = await f.begin()
  f.person.id = 43
  assert.equal(pair(await finish(), 'spool_session'), undefined)
  assert.equal(await f.store.userByGithub('42'), null)
  f.person.id = 42
  const firstLogin = await f.signIn(), secondLogin = await f.signIn()
  const { csrf, ...view } = await (await f.ask(account, { headers: firstLogin })).json()
  assert.deepEqual(view, { user: { login: 'invited' }, until: scope.until })
  assert.ok(csrf)
  assert.equal((await f.ask(signout, post(firstLogin, 'wrong'))).status, 403)
  assert.equal((await f.ask(signout, post(secondLogin, csrf))).status, 403)
  assert.equal((await f.ask(signout, post(firstLogin, csrf, 'https://other.example.invalid'))).status, 403)
  assert.equal((await f.ask(signout, post(firstLogin, csrf))).status, 200)
  assert.equal((await f.ask(session, { headers: firstLogin })).status, 401)
  assert.equal((await f.ask(session, { headers: secondLogin })).status, 200)
  const calls = JSON.stringify(f.statements)
  for (const value of [csrf, firstLogin.cookie.split('=')[1], '192.0.2.1']) assert.ok(!calls.includes(value))
  assert.ok(f.statements.every(({ params }) => params[0] === invitationId))
})

test('withdrawal during issuance lets the callback undo the insert', async t => {
  const f = rig(t), finish = await f.begin()
  let inserted = false
  f.server.store = previewStore({ ...f.options, query: async (text, params) => {
    const rows = await f.query(text, params)
    if (text.includes('INSERT INTO spool_browser.sessions')) {
      inserted = true
      delete f.env.SPOOL_STAGING_GITHUB_ID
      f.db.exec('UPDATE spool_browser.invitation SET revoked_at=1')
    }
    return rows
  } })
  const reply = await finish()
  assert.ok(inserted)
  assert.equal(reply.status, 503)
  assert.equal(reply.headers.get('set-cookie'), null)
  assert.equal(f.db.prepare('SELECT count(*) n FROM spool_browser.sessions').get().n, 0)
})

test('the actual four route buckets cap attempts and roll forward by whole minutes', async t => {
  const f = rig(t)
  for (let n = 1; n <= 21; n++) {
    const reply = await f.ask(start, { headers: { 'x-forwarded-for': '198.51.100.' + n } },
      { clientIp: n % 2 ? '::ffff:192.0.2.1' : '192.0.2.1' })
    assert.equal(reply.status, n <= 20 ? 303 : 429)
    if (n === 21) assert.equal(Number(reply.headers.get('retry-after')), (minute + 60000 - ms) / 1000)
  }
  for (let n = 1; n <= 31; n++) assert.equal((await f.ask(session)).status, n <= 30 ? 401 : 429)
  for (const key of ['auth-callback:192.0.2.1', 'auth-signout:192.0.2.1', 'auth-session:2001:db8::1']) {
    const results = await Promise.all(Array.from({ length: 35 }, () => f.store.hitLimit(key, minute)))
    assert.deepEqual(results, Array.from({ length: 35 }, (_, i) => Math.min(31, i + 1)))
  }
  for (const bad of ['other:192.0.2.1', 'auth-session:garbage', 'auth-github:192.0.2.1,192.0.2.2']) {
    await assert.rejects(f.store.hitLimit(bad, minute))
  }
  await assert.rejects(f.store.hitLimit(bucket, minute + 60000))
  f.time.ms = f.clock.ms = minute + 60000
  assert.equal(await f.store.hitLimit(bucket, minute + 60000), 1)
  await assert.rejects(f.store.hitLimit(bucket, minute))
  assert.equal(await f.store.hitLimit(bucket, minute + 60000), 2)
})

test('a full limiter refuses an unknown bucket without clearing the current window', async t => {
  const f = rig(t)
  assert.equal(await f.store.hitLimit(bucket, minute), 1)
  const add = f.db.prepare('INSERT INTO spool_browser.rate_limits VALUES (?,?,?, ?,1)')
  for (let n = 1; n < 4096; n++) add.run(invitationId, n, String(n).padStart(64, '0'), minute)
  await assert.rejects(f.store.hitLimit('auth-github:192.0.2.2', minute))
  assert.equal(await f.store.hitLimit(bucket, minute), 2)
  f.time.ms = f.clock.ms = minute + 60000
  assert.equal(await f.store.hitLimit('auth-github:192.0.2.2', minute + 60000), 1)
  assert.equal(f.db.prepare('SELECT count(*) n FROM spool_browser.rate_limits').get().n, 4096)
})

test('wrong rows, ambiguous results and transport errors fail closed without retries or diagnostics', async t => {
  const f = rig(t)
  for (const result of [[{ ok: 1, extra: true }], [{ ok: '1' }], [{ ok: 1 }, { ok: 1 }], null, {}]) {
    const store = previewStore({ ...f.options, query: async () => result })
    await assert.rejects(store.ready(scope))
  }
  for (const row of [{ ...token, session_hash: 'b'.repeat(64) }, { ...token, expires_at: '01' },
    { ...token, expires_at: '1900000060.0' }, { ...token, expires_at: scope.until + 1 }]) {
    const store = previewStore({ ...f.options, query: async () => [row] })
    await assert.rejects(store.sessionByHash(token.session_hash, ms))
  }
  let attempts = 0
  const broken = previewStore({ ...f.options, query: async () => { attempts++; throw new Error('private detail') } })
  await assert.rejects(broken.createSession(token), { message: 'Browser store unavailable' })
  assert.equal(attempts, 1)
  f.server.store = broken
  const reply = await f.ask(start)
  assert.equal(reply.status, 503)
  assert.doesNotMatch(await reply.text(), /private detail/)
})

test('a longer invitation cannot extend either lifetime on a skewed database clock', async t => {
  const f = rig(t), until = first + 30 * 86400
  f.db.prepare('UPDATE spool_browser.invitation SET until_at=?').run(until)
  const store = previewStore({ ...f.options, scope: { ...scope, until } })
  assert.equal(await store.ready({ ...scope, until }), true)
  await store.upsertUser(owner)
  const request = { ...state, expires_at: first + 600 }
  const session = { ...token, expires_at: first + 14 * 86400 }
  await assert.rejects(store.saveOauth({ ...request, expires_at: request.expires_at + 1 }))
  await assert.rejects(store.createSession({ ...session, expires_at: session.expires_at + 1 }))
  f.time.ms -= 1000
  await assert.rejects(store.saveOauth(request))
  await assert.rejects(store.createSession(session))
  f.time.ms = ms
  await store.saveOauth(request)
  await store.createSession(session)
  assert.deepEqual(await store.takeOauth(request.state, ms), request)
  assert.deepEqual(await store.sessionByHash(session.session_hash, ms), session)
})

test('new issuance clears expired records without touching live ones', async t => {
  const { store, db, clock, time } = rig(t)
  await store.upsertUser(owner)
  const rows = table => db.prepare('SELECT count(*) n FROM spool_browser.' + table).get().n
  await store.saveOauth(state)
  await store.createSession(token)
  for (const [id, offset] of [['a', 1], ['b', 2]]) {
    clock.ms = time.ms = ms + (offset - 1) * 1000
    await store.saveOauth({ ...state, state: id.repeat(22), expires_at: first + offset })
    await store.createSession({ ...token, session_hash: id.repeat(64), expires_at: first + offset })
  }
  assert.equal(rows('oauth_states'), 2)
  assert.equal(rows('sessions'), 2)
  assert.deepEqual(await store.takeOauth(state.state, clock.ms), state)
  assert.deepEqual(await store.sessionByHash(token.session_hash, clock.ms), token)
})

test('time spent waiting counts for both one-time state and browser reads', async t => {
  const f = rig(t)
  await f.store.upsertUser(owner)
  await f.store.createSession(token)
  await f.store.saveOauth(state)
  const late = previewStore({ ...f.options, query: async (...args) => {
    const rows = await f.query(...args)
    f.clock.ms = ms + 60000
    return rows
  } })
  assert.equal(await late.takeOauth(state.state, ms), null)
  f.clock.ms = ms
  assert.equal(await late.sessionByHash(token.session_hash, ms), null)
  assert.equal(await f.store.takeOauth(state.state, ms), null)
})

test('only ready private relations can serve the preview and none are initialized on demand', async t => {
  const f = rig(t)
  f.db.exec('DROP TABLE spool_browser.rate_limits')
  assert.equal((await f.ask('/account')).status, 503)
  assert.equal(f.db.prepare("SELECT count(*) n FROM spool_browser.sqlite_schema WHERE name='rate_limits'").get().n, 0)
  assert.equal(f.calls.length, 0)
})

test('an async cleanup cannot change the exact state or session selected for issuance', async t => {
  const { store } = rig(t)
  await store.upsertUser(owner)
  const pending = { ...state }, issuing = store.saveOauth(pending)
  pending.state = 'q'.repeat(22)
  await issuing
  assert.deepEqual(await store.takeOauth(state.state, ms), state)
  const row = { ...token }, created = store.createSession(row)
  row.session_hash = 'f'.repeat(64)
  await created
  assert.deepEqual(await store.sessionByHash(token.session_hash, ms), token)
})

test('a canceled or failed replacement leaves the previous browser intact', async t => {
  const f = rig(t), previous = await f.signIn()
  const canceled = await (await f.begin())('error=access_denied')
  assert.equal(pair(canceled, 'spool_session'), undefined)
  assert.equal(f.calls.length, 2)
  const replace = async () => {
    const init = await f.ask(start)
    const pending = new URL(init.headers.get('location')).searchParams.get('state')
    const cookie = previous.cookie + '; ' + pair(init, 'spool_oauth')
    return f.ask(callback + '?code=synthetic&state=' + pending, { headers: { cookie } })
  }
  let firstDelete = true
  f.server.store = previewStore({ ...f.options, query: async (text, params) => {
    if (firstDelete && text.includes('DELETE FROM spool_browser.sessions') && text.includes('session_hash = $6')) {
      firstDelete = false
      throw new Error('Synthetic deletion failure')
    }
    return f.query(text, params)
  } })
  assert.equal(pair(await replace(), 'spool_session'), undefined)
  assert.equal(firstDelete, false)
  assert.equal(f.db.prepare('SELECT count(*) n FROM spool_browser.sessions').get().n, 1)
  assert.equal((await f.ask(session, { headers: previous })).status, 200)
  const next = pair(await replace(), 'spool_session')
  assert.ok(next)
  assert.equal((await f.ask(session, { headers: previous })).status, 401)
  assert.equal((await f.ask(session, { headers: { cookie: next } })).status, 200)
})
