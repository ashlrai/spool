import test from 'node:test'
import assert from 'node:assert/strict'
import { execFileSync, spawn } from 'node:child_process'
import { createHash, createHmac, pbkdf2Sync, randomBytes } from 'node:crypto'
import { existsSync, mkdtempSync, readdirSync, rmSync, writeFileSync } from 'node:fs'
import { createServer } from 'node:net'
import { tmpdir } from 'node:os'
import { join } from 'node:path'
import { place, postgres } from './postgres.mjs'
import { openStore } from './store.mjs'

const secret = 'p@ss: w/ö'
const number = (value, size = 4) => { const out = Buffer.alloc(size); out.writeIntBE(value, 0, size); return out }
const say = (type, ...parts) => {
  const body = Buffer.concat(parts.map(part => (Buffer.isBuffer(part) ? part : Buffer.from(part + '\0'))))
  return Buffer.concat([Buffer.from(type), number(body.length + 4), body])
}
const READY = say('Z', Buffer.from('I'))

/** A stand-in that signs people in as Postgres does and answers each statement with its values.
 * `way` is what it asks for first, `liar` does not know the password itself. */
async function standIn({ way = 10, liar = false, answer } = {}) {
  const seen = { lines: 0, statements: [], raw: '' }, open = []
  const server = createServer(socket => {
    seen.lines++
    open.push(socket)
    let rest = Buffer.alloc(0), begun = false, first, nonce
    const salt = randomBytes(16)
    // Byte by byte, because nobody promises where a message is cut.
    const send = data => { if (data.length < 400) for (const byte of data) socket.write(Buffer.from([byte])); else socket.write(data) }
    const values = []
    const on = (type, body) => {
      if (type === 'p' && !first) {
        first = body.toString('utf8', body.indexOf(0) + 5).replace('n,,', '')
        nonce = first.split('r=')[1] + 'server'
        return send(say('R', number(11), Buffer.from(`r=${nonce},s=${salt.toString('base64')},i=4096`)))
      }
      if (type === 'p') {
        const [last, proof] = body.toString().split(',p=')
        const all = [first, `r=${nonce},s=${salt.toString('base64')},i=4096`, last].join(',')
        const hmac = (key, text) => createHmac('sha256', key).update(text).digest()
        const salted = pbkdf2Sync(secret, salt, 4096, 32, 'sha256')
        const stored = createHash('sha256').update(hmac(salted, 'Client Key')).digest()
        const key = Buffer.from(hmac(stored, all).map((byte, at) => byte ^ Buffer.from(proof, 'base64')[at]))
        if (!createHash('sha256').update(key).digest().equals(stored)) return send(say('E', 'SFATAL', 'C28P01', Buffer.from([0])))
        const own = liar ? randomBytes(32) : hmac(hmac(salted, 'Server Key'), all)
        return send(Buffer.concat([say('R', number(12), Buffer.from('v=' + own.toString('base64'))), say('R', number(0)), say('S', 'a', 'b'), READY]))
      }
      if (type === 'P') seen.statements.push(body.toString('utf8', 1, body.indexOf(0, 1)))
      if (type === 'B') {
        values.length = 0
        for (let n = body.readInt16BE(4), at = 6; n > 0; n--) {
          const size = body.readInt32BE(at)
          values.push(size < 0 ? null : body.toString('utf8', at + 4, at + 4 + size))
          at += 4 + Math.max(size, 0)
        }
      }
      if (type === 'S') {
        if (answer) return answer(socket, send, seen)
        const field = (name, kind) => Buffer.concat([Buffer.from(name + '\0'), number(0), number(0, 2), number(kind), number(-1, 2), number(-1), number(0, 2)])
        const cells = values.map(value => (value === null ? number(-1) : Buffer.concat([number(Buffer.byteLength(value)), Buffer.from(value)])))
        send(Buffer.concat([
          say('1'), say('2'), say('N', 'a notice'), say('T', number(values.length, 2), ...values.map((_, at) => field('v' + at, [25, 23, 16][at] ?? 25))),
          say('D', number(values.length, 2), ...cells), say('C', 'SELECT 1'), READY,
        ]))
      }
    }
    socket.on('error', () => {})
    socket.on('data', data => {
      seen.raw += data.toString('latin1')
      rest = Buffer.concat([rest, data])
      if (!begun && rest.length >= 4 && rest.length >= rest.readInt32BE(0)) {
        rest = rest.subarray(rest.readInt32BE(0)); begun = true
        send(way === 10 ? say('R', number(10), 'SCRAM-SHA-256', Buffer.from([0])) : say('R', number(way)))
      }
      while (begun && rest.length >= 5 && rest.length > rest.readInt32BE(1)) {
        const size = rest.readInt32BE(1), body = rest.subarray(5, size + 1), type = String.fromCharCode(rest[0])
        rest = rest.subarray(size + 1)
        on(type, body)
      }
    })
  })
  await new Promise(done => server.listen(0, '127.0.0.1', done))
  const url = (password = secret) => `postgres://spool.team:${encodeURIComponent(password)}@127.0.0.1:${server.address().port}/cloud`
  return { seen, url, close: () => { server.close(); for (const socket of open) socket.destroy() } }
}
const code = expected => error => error.code === expected && !JSON.stringify([error.message, error]).includes(secret)

test('statements and values go apart, and come back as what they are', async () => {
  const { seen, url, close } = await standIn()
  try {
    const query = postgres(url())
    const odd = "Robert'); drop table users; -- é $2"
    assert.deepEqual(await query('SELECT $1, $2, $3, $4', [odd, 42, true, null]), [{ v0: odd, v1: 42, v2: false, v3: null }])
    const all = await Promise.all(Array.from({ length: 20 }, (_, n) => query('SELECT $1', [n])))
    assert.deepEqual(all.map(([row]) => row.v0), Array.from({ length: 20 }, (_, n) => String(n)))
    assert.equal(seen.lines, 1)
    assert.equal(seen.statements[0], 'SELECT $1, $2, $3, $4')
    assert.ok(!seen.raw.includes('p@ss'), 'the password went over the line')
  } finally { close() }
})

test('a wrong password, a server that does not know it and one that asks to read it are refused', async () => {
  for (const [options, password, expected] of [[{}, 'no', '28P01'], [{ liar: true }, secret, 'server'], [{ way: 3 }, secret, 'sign-in']]) {
    const { seen, url, close } = await standIn(options)
    try {
      await assert.rejects(postgres(url(password))('SELECT 1'), code(expected))
      assert.equal(seen.statements.length, 0)
      assert.ok(!seen.raw.includes('p@ss'))
    } finally { close() }
  }
})

test('after a mistake the line stays, after a cut or a silence the next question gets a new one', async () => {
  let turn = 0
  const { seen, url, close } = await standIn({ answer(socket, send) {
    turn++
    if (turn === 1) send(Buffer.concat([say('E', 'SERROR', 'C42P01', Buffer.from([0])), READY]))
    if (turn === 3) socket.destroy()
    if (turn === 2 || turn === 5) send(Buffer.concat([say('C', 'SELECT 0'), READY]))
  } })
  try {
    const query = postgres(url(), { limit: 400 })
    await assert.rejects(query('SELECT 1'), code('42P01'))
    assert.deepEqual(await query('SELECT 2'), [])
    assert.equal(seen.lines, 1)
    await assert.rejects(query('UPDATE plan SET done = true'), code('line'))
    await assert.rejects(query('SELECT 4'), code('time'))
    assert.deepEqual(await query('SELECT 5'), [])
    assert.equal(seen.lines, 3)
  } finally { close() }
})

test('a database elsewhere is reached only over an encrypted line', async () => {
  assert.deepEqual(place('postgresql://postgres.ref:p%40@aws-0-eu-central-1.pooler.supabase.com:6543/postgres?sslmode=disable', 'pem'), {
    host: 'aws-0-eu-central-1.pooler.supabase.com', port: 6543, ca: 'pem', tls: true, user: 'postgres.ref', password: 'p@', database: 'postgres',
  })
  // This one offers none, so it hears no name and no password.
  let heard = Buffer.alloc(0)
  const server = createServer(socket => socket.on('error', () => {}).on('data', data => { heard = Buffer.concat([heard, data]); socket.write('N') }))
  await new Promise(done => server.listen(0, '127.0.0.1', done))
  try {
    const query = postgres(`postgres://spool:${encodeURIComponent(secret)}@127.0.0.1:${server.address().port}/cloud?sslmode=require`)
    await assert.rejects(query('SELECT 1'), code('tls'))
    assert.equal(heard.length, 8)
  } finally { server.close() }
})

const folders = existsSync('/usr/lib/postgresql') ? readdirSync('/usr/lib/postgresql').map(name => join('/usr/lib/postgresql', name, 'bin')) : []
const programs = folders.find(folder => existsSync(join(folder, 'initdb')))
const real = programs && process.getuid?.() !== 0

test('sign-in, plans and leases are kept by a real Postgres', { skip: !real && 'This computer has no Postgres to try.' }, async () => {
  const root = mkdtempSync(join(tmpdir(), 'spool-postgres-'))
  let server
  try {
    writeFileSync(join(root, 'password'), secret)
    execFileSync(join(programs, 'initdb'), ['-D', join(root, 'data'), '-U', 'spool', '-A', 'scram-sha-256', '--pwfile', join(root, 'password'), '-E', 'UTF8', '--no-sync'], { stdio: 'pipe' })
    const free = createServer()
    await new Promise(done => free.listen(0, '127.0.0.1', done))
    const { port } = free.address()
    await new Promise(done => free.close(done))
    server = spawn(join(programs, 'postgres'), ['-D', join(root, 'data'), '-p', String(port), '-c', 'listen_addresses=127.0.0.1', '-c', 'fsync=off', '-c', 'unix_socket_directories='], { stdio: 'ignore' })
    const env = { DATABASE_URL: `postgres://spool:${encodeURIComponent(secret)}@127.0.0.1:${port}/postgres` }
    // With a function of its own to ask, each is a process of its own.
    const open = () => openStore({ env, fetcher: () => assert.fail('nothing goes over HTTPS') })
    const store = open(), other = open()
    for (let i = 0; ; i++) {
      try { await store.ready(); break } catch (error) { if (i > 100) throw error; await new Promise(done => setTimeout(done, 100)) }
    }
    await other.ready()
    // Whoever is not its owner sees no row of a table.
    const ask = postgres(env.DATABASE_URL)
    const shown = await ask("SELECT relname FROM pg_class WHERE relkind = 'r' AND relnamespace = 'public'::regnamespace AND NOT relrowsecurity")
    assert.deepEqual(shown, [])
    const now = Date.now(), later = Math.floor(now / 1000) + 600
    const user = await store.upsertUser({ user_id: 'u1', github_id: '42', login: 'one', name: 'Zoë' })
    assert.equal((await other.upsertUser({ user_id: 'u2', github_id: '42', login: 'two', name: 'Zoë' })).user_id, 'u1')
    assert.equal(user.name, 'Zoë')
    await store.createSession({ user_id: 'u1', session_hash: 'h', expires_at: later })
    assert.equal((await other.sessionByHash('h', now)).user_id, 'u1')
    assert.equal(await other.sessionByHash('h', now + 601_000), null)
    await store.createDevice({ device_hash: 'd', user_code: 'ABCD', status: 'pending', expires_at: later })
    assert.deepEqual([await store.approveDevice('d', 'u1'), await other.approveDevice('d', 'u1')], [true, false])
    assert.deepEqual([(await other.consumeDevice('d')).user_id, await store.consumeDevice('d')], ['u1', null])
    // A code that was used is there for a minute more.
    assert.equal((await store.deviceByHash('d', now)).user_id, 'u1')
    assert.equal(await store.deviceByHash('d', now + 120_000), null)
    assert.deepEqual([await store.hitLimit('b', 1), await other.hitLimit('b', 1)], [1, 2])
    // What is over goes as soon as something of its kind comes.
    const count = async table => (await ask(`SELECT count(*)::int AS n FROM ${table}`))[0].n
    const day = 24 * 3600_000
    assert.equal(await store.hitLimit('c', 2 * day), 1)
    assert.equal(await count('rate_limits'), 1)
    assert.equal(await store.hitLimit('d', 2 * day + 60_000), 1)
    assert.deepEqual([await store.hitLimit('c', 2 * day), await count('rate_limits')], [2, 2])
    const ended = Math.floor(now / 1000) - 1
    await ask('UPDATE login_codes SET expires_at = $1', [ended])
    await store.createSession({ user_id: 'u1', session_hash: 'over', expires_at: ended })
    await store.saveOauth({ state: 'over', verifier: 'v', next: '/', expires_at: ended })
    await store.createDevice({ device_hash: 'e', user_code: 'ABCD', status: 'pending', expires_at: later })
    await store.createSession({ user_id: 'u1', session_hash: 'i', expires_at: later })
    await store.saveOauth({ state: 'new', verifier: 'v', next: '/', expires_at: later })
    assert.deepEqual([await count('login_codes'), await count('sessions'), await count('oauth_states')], [1, 2, 1])
    await store.saveEntitlement({ user_id: 'u1', plan: 'pro', status: 'active', stripe_customer_id: 'cus', stripe_subscription_id: 'sub' })
    assert.equal((await other.entitlementByCustomer('cus')).plan, 'pro')
    // Of two events about one subscription the later one counts, also when both come at once.
    const event = (at, status) => ({ user_id: 'u1', plan: 'pro', status, at, stripe_customer_id: 'cus', stripe_subscription_id: 'sub' })
    for (let at = 100; at < 200; at += 10) {
      await Promise.all([store.saveEntitlement(event(at + 1, 'canceled')), other.saveEntitlement(event(at, 'active'))])
      assert.equal((await store.entitlement('u1')).status, 'canceled')
    }
    // The seats of the last one stay, and one that says none has none.
    await store.saveEntitlement({ ...event(191, 'active'), seats: 5 })
    assert.equal(Number((await other.entitlement('u1')).seats), 5)
    await store.saveEntitlement(event(191, 'canceled'))
    assert.equal(Number((await other.entitlement('u1')).seats), 0)
    // Two of one second both count, and so does one that does not say when it was.
    for (const [at, status, now = status] of [[191, 'active'], [undefined, 'past_due'], [190, 'active', 'past_due'], [191, 'active']]) {
      await other.saveEntitlement(event(at, status))
      assert.equal((await store.entitlement('u1')).status, now)
    }
    // The end of a subscription counts before all else, also in a database from before it was kept.
    await ask('ALTER TABLE subscription_events DROP COLUMN ended')
    const newer = open()
    await newer.ready()
    await newer.saveEntitlement({ ...event(150, 'canceled'), ended: true })
    for (const at of [191, 300, undefined]) {
      await store.saveEntitlement(event(at, 'active'))
      assert.equal((await other.entitlement('u1')).status, 'canceled')
    }
    // The customer of an account is kept before it buys, and the first one stays.
    await store.upsertUser({ user_id: 'u3', github_id: '44', login: 'three', name: null })
    const [customer, same] = await Promise.all([store.keepCustomer('u3', 'cus_a'), other.keepCustomer('u3', 'cus_b')])
    assert.equal(customer, same)
    const { plan, stripe_customer_id } = await store.entitlementByCustomer(customer)
    assert.deepEqual([plan, stripe_customer_id], ['', customer])
    assert.equal(await store.keepCustomer('u1', 'cus_a'), 'cus')
    // Only the one that Stripe does not know any more gives way.
    assert.equal(await store.keepCustomer('u1', 'cus_a', 'cus_z'), 'cus')
    assert.equal(await store.keepCustomer('u1', 'cus_a', 'cus'), 'cus_a')
    // What a month may cost is for one person, and nothing is a limit too.
    for (const cents of [2000, 0, null]) {
      await store.saveCap('u1', cents)
      assert.deepEqual([await other.ownCap('u1'), await other.ownCap('u3')], [cents, null])
    }
    const lease = { user_id: 'u1', factory_id: 'f', holder: 'a', epoch: 7 }
    await store.addFactory({ user_id: 'u1', factory_id: 'f' })
    assert.equal(await store.usage('u1', 'factories'), 1)
    await store.saveCheckpoint({ user_id: 'u1', factory_id: 'f', body: '{"jobs":[]}' })
    assert.equal((await other.checkpointOf('u1', 'f')).body, '{"jobs":[]}')
    // Of two that save from the same version, one is too late, also with letters that are not English.
    let base = createHash('sha256').update('{"jobs":[]}').digest('hex')
    for (const word of ['Zoë', 'Привет', '你好 \\u0000 😀']) {
      const bodies = ['one', 'two'].map(name => JSON.stringify({ name, word }))
      const saved = await Promise.all([store, other].map((one, at) => one.saveCheckpoint({ user_id: 'u1', factory_id: 'f', body: bodies[at] }, base)))
      assert.deepEqual([...saved].sort(), [false, true])
      const { body } = await store.checkpointOf('u1', 'f')
      assert.equal(body, bodies[saved.indexOf(true)])
      base = createHash('sha256').update(body).digest('hex')
    }
    assert.equal(await store.saveCheckpoint({ user_id: 'u1', factory_id: 'none', body: '{}' }, base), false)
    await store.saveGrant({ user_id: 'u1', grant_id: 'g', ciphertext: 'c', scope: 'plan.claude' })
    assert.deepEqual((await other.grants('u1')).map(row => row.scope), ['plan.claude'])
    // A name that somebody gave stays, also in a database from before there were names.
    await ask('ALTER TABLE grants DROP COLUMN name')
    const next = open()
    await next.ready()
    await next.saveGrant({ user_id: 'u1', grant_id: 'h', ciphertext: 'c', scope: 'computer.hetzner', name: 'Build box' })
    assert.deepEqual((await other.grants('u1')).map(row => row.name), [null, 'Build box'])
    // Without an ID it is about the factory that was at work last, whatever is written since.
    for (const factory_id of ['g', 'h', 'i']) await store.addFactory({ user_id: 'u1', factory_id })
    await store.beat('u1', 'h')
    await store.addFactory({ user_id: 'u1', factory_id: 'f', pool_sha256: 'other' })
    assert.deepEqual((await store.factories('u1')).map(row => row.factory_id), ['h', 'f', 'g', 'i'])
    // Whoever linked a factory first keeps it.
    await store.upsertUser({ user_id: 'u2', github_id: '43', login: 'other', name: null })
    assert.deepEqual([await other.addFactory({ user_id: 'u2', factory_id: 'f' }), await other.addFactory({ user_id: 'u1', factory_id: 'f' })], [false, true])
    assert.deepEqual(await store.factories('u2'), [])
    assert.deepEqual((await Promise.all([store.takeLease(lease), other.takeLease(lease)])).sort(), [false, true])
  } finally {
    if (server) { const gone = new Promise(done => server.once('exit', done)); server.kill('SIGINT'); await gone }
    rmSync(root, { recursive: true, force: true })
  }
})
