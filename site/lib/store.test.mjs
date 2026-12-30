import test from 'node:test'
import assert from 'node:assert/strict'
import { execFileSync } from 'node:child_process'
import { copyFileSync, mkdirSync, mkdtempSync, readFileSync, readdirSync, rmSync } from 'node:fs'
import { tmpdir } from 'node:os'
import { dirname, join, relative, resolve } from 'node:path'
import { fileURLToPath, pathToFileURL } from 'node:url'
import { createServer } from 'node:net'
import { createHash, createHmac, pbkdf2Sync, randomBytes, timingSafeEqual } from 'node:crypto'
import { openStore } from './store.mjs'

const site = resolve(dirname(fileURLToPath(import.meta.url)), '..')

function i32(n) { const b = Buffer.alloc(4); b.writeInt32BE(n); return b }
function cstr(s) { return Buffer.concat([Buffer.from(s), Buffer.from([0])]) }
function msg(type, body) { return Buffer.concat([Buffer.from(type), i32(body.length + 4), body]) }
function cstring(buf, offset = 0) {
  const end = buf.indexOf(0, offset)
  return { text: buf.subarray(offset, end).toString('utf8'), offset: end + 1 }
}

/** A database that knows which tables it has, and refuses to make one twice. */
async function database(down = []) {
  const tables = new Set(), asked = [], leases = new Map()
  const password = 'secret'
  const server = createServer(socket => {
    if (down.shift()) { socket.destroy(); return }
    let buf = Buffer.alloc(0), step = 'startup', query = ''
    const nonce = randomBytes(18).toString('base64url')
    const salt = randomBytes(16)
    const iterations = 4096
    let clientFirstBare = '', serverFirst = ''
    const send = data => socket.write(data)
    const ready = () => send(msg('Z', Buffer.from('I')))
    const fail = text => { send(msg('E', Buffer.concat([cstr('SERROR'), cstr('C42P07'), cstr('M' + text), Buffer.from([0])]))); }
    const rows = (fields, values) => {
      const desc = Buffer.concat([Buffer.from([0, fields.length]), ...fields.flatMap(name => [
        cstr(name), i32(0), Buffer.from([0, 0]), i32(25), Buffer.from([0, 0]), i32(-1), Buffer.from([0, 0]),
      ])])
      send(msg('T', desc))
      for (const row of values) {
        send(msg('D', Buffer.concat([Buffer.from([0, row.length]), ...row.flatMap(value => {
          const body = Buffer.from(String(value))
          return [i32(body.length), body]
        })])))
      }
      send(msg('C', cstr('SELECT ' + values.length)))
    }
    socket.on('data', chunk => {
      buf = Buffer.concat([buf, chunk])
      while (buf.length >= (step === 'startup' ? 8 : 5)) {
        if (step === 'startup') {
          const len = buf.readInt32BE(0)
          if (buf.length < len) return
          const code = buf.readInt32BE(4)
          buf = buf.subarray(len)
          if (code === 80877103) { send(Buffer.from('N')); continue }
          step = 'auth'
          send(msg('R', Buffer.concat([i32(10), cstr('SCRAM-SHA-256'), Buffer.from([0])])))
          continue
        }
        const type = String.fromCharCode(buf[0])
        const len = buf.readInt32BE(1)
        if (buf.length < 1 + len) return
        const body = buf.subarray(5, 1 + len)
        buf = buf.subarray(1 + len)
        if (type === 'p' && step === 'auth') {
          if (!clientFirstBare) {
            const mechEnd = body.indexOf(0)
            const size = body.readInt32BE(mechEnd + 1)
            const text = body.subarray(mechEnd + 5, mechEnd + 5 + size).toString('utf8')
            clientFirstBare = text.replace(/^n,,/, '')
            const clientNonce = /r=([^,]+)/.exec(clientFirstBare)[1]
            serverFirst = `r=${clientNonce}${nonce},s=${salt.toString('base64')},i=${iterations}`
            send(msg('R', Buffer.concat([i32(11), Buffer.from(serverFirst)])))
          } else {
            const text = body.toString('utf8')
            const proof = /p=([^,]+)/.exec(text)[1]
            const without = text.replace(/,p=[^,]+$/, '')
            const salted = pbkdf2Sync(password, salt, iterations, 32, 'sha256')
            const clientKey = createHmac('sha256', salted).update('Client Key').digest()
            const stored = createHash('sha256').update(clientKey).digest()
            const auth = `${clientFirstBare},${serverFirst},${without}`
            const sig = createHmac('sha256', stored).update(auth).digest()
            const expect = Buffer.alloc(clientKey.length)
            for (let i = 0; i < clientKey.length; i++) expect[i] = clientKey[i] ^ sig[i]
            const got = Buffer.from(proof, 'base64')
            if (got.length !== expect.length || !timingSafeEqual(got, expect)) { socket.end(); return }
            const serverKey = createHmac('sha256', salted).update('Server Key').digest()
            send(msg('R', Buffer.concat([i32(12), Buffer.from('v=' + createHmac('sha256', serverKey).update(auth).digest().toString('base64'))])))
            send(msg('R', i32(0)))
            ready()
            step = 'ready'
          }
          continue
        }
        if (type === 'P') { query = cstring(body, cstring(body).offset).text; send(msg('1', Buffer.alloc(0))); continue }
        if (type === 'B') {
          const params = []
          let offset = cstring(body).offset
          offset = cstring(body, offset).offset
          const formats = body.readInt16BE(offset); offset += 2 + formats * 2
          const count = body.readInt16BE(offset); offset += 2
          for (let i = 0; i < count; i++) {
            const size = body.readInt32BE(offset); offset += 4
            if (size < 0) params.push(null)
            else { params.push(body.subarray(offset, offset + size).toString('utf8')); offset += size }
          }
          socket.params = params
          send(msg('2', Buffer.alloc(0)))
          continue
        }
        if (type === 'D') { send(msg('n', Buffer.alloc(0))); continue }
        if (type === 'E') {
          asked.push(query)
          if (query.includes('information_schema')) { rows(['table_name'], [...tables].map(name => [name])); continue }
          const [, sure, made] = /^create table (if not exists )?(\w+)/i.exec(query) ?? []
          if (made && tables.has(made) && !sure) { fail('already exists'); continue }
          if (made) tables.add(made)
          const about = /^(?:alter table|create policy \w+ on) (\w+)/i.exec(query)?.[1]
          if (about && !tables.has(about)) { fail('missing'); continue }
          if (/WHERE leases\.epoch < EXCLUDED\.epoch RETURNING/.test(query)) {
            const [user, factory, , epoch] = socket.params ?? []
            const key = user + ':' + factory
            const current = leases.get(key)
            if (current !== undefined && Number(epoch) <= current) { rows(['epoch'], []); continue }
            leases.set(key, Number(epoch))
            rows(['epoch'], [[epoch]])
            continue
          }
          send(msg('C', cstr('OK')))
          continue
        }
        if (type === 'S') { ready(); continue }
        if (type === 'X') { socket.end(); return }
      }
    })
  })
  await new Promise(resolve => server.listen(0, '127.0.0.1', resolve))
  const { port } = server.address()
  let serial = 0
  const url = name => `postgresql://postgres:${password}@127.0.0.1:${port}/${name}?sslmode=disable`
  return {
    tables, asked, server,
    open: () => openStore({ env: { DATABASE_URL: url('p' + (++serial)) } }),
    same: url('same'),
  }
}

/** The files that a function has on Vercel: its modules and what they name for reading. */
function packed(entry, found = new Set()) {
  if (found.has(entry)) return found
  found.add(entry)
  if (!entry.endsWith('.mjs')) return found
  const text = readFileSync(entry, 'utf8')
  for (const [, name] of text.matchAll(/(?:from|import)\s+'(\.[^']+)'/g)) packed(resolve(dirname(entry), name), found)
  for (const [, name] of text.matchAll(/(?:new URL\(|join\(here, )'([^']+)'/g)) {
    try { readFileSync(resolve(dirname(entry), name)); packed(resolve(dirname(entry), name), found) } catch { /* One of several places. */ }
  }
  return found
}

test('every function starts with the files that Vercel gives it', () => {
  const all = readdirSync(join(site, 'api'), { recursive: true }).map(name => join(site, 'api', name))
  const entries = all.filter(name => name.endsWith('.mjs') && !name.endsWith('.test.mjs'))
  assert.ok(entries.length > 15, 'the functions are somewhere else now')
  const root = mkdtempSync(join(tmpdir(), 'spool-functions-'))
  try {
    for (const file of new Set(entries.flatMap(entry => [...packed(entry)]))) {
      const to = join(root, relative(site, file))
      mkdirSync(dirname(to), { recursive: true })
      copyFileSync(file, to)
    }
    const urls = entries.map(entry => pathToFileURL(join(root, relative(site, entry))).href)
    // Nobody has set anything yet, so sign-in says that it is not there, and breaks nothing.
    const run = `for (const url of ${JSON.stringify(urls)}) await import(url)
      const { GET } = await import(${JSON.stringify(urls.find(url => url.endsWith('auth/github.mjs')))})
      const reply = await GET(new Request('https://spoolsf.com/api/auth/github'))
      console.log(reply.status, await reply.text())`
    const out = execFileSync(process.execPath, ['--input-type=module', '-e', run], { cwd: root, env: { PATH: process.env.PATH, VERCEL: '1' }, encoding: 'utf8' })
    assert.equal(out, '503 {"error":"Sign-in is unavailable"}\n')
  } finally { rmSync(root, { recursive: true }) }
})

test('a second process finds the tables of the first one', async () => {
  const db = await database()
  try {
    const first = db.open()
    await first.ready()
    first.close()
    assert.ok(['users', 'leases', 'webhook_events', 'checkpoints'].every(name => db.tables.has(name)), [...db.tables].join())
    db.asked.length = 0
    // And its requests look for them once, all together.
    const same = openStore({ env: { DATABASE_URL: db.same } })
    for (let i = 0; i < 3; i++) await same.ready()
    same.close()
    assert.equal(db.asked.length, 1, db.asked.join('\n'))
    // Tables that came later are added, and nothing else is touched.
    db.tables.delete('checkpoints')
    db.asked.length = 0
    const later = db.open()
    await later.ready()
    later.close()
    assert.deepEqual(db.asked.slice(1).map(text => text.split('(')[0].trim()), ['create table if not exists checkpoints'])
  } finally { db.server.close() }
})

test('a database that was away for a moment is asked again', async () => {
  const db = await database([true])
  try {
    const store = db.open()
    await assert.rejects(store.ready())
    await store.ready()
    store.close()
  } finally { db.server.close() }
})

test('of two computers that ask for one epoch, only one gets the lease', async () => {
  const row = { user_id: 'u', factory_id: 'f', holder: 'u' }
  const memory = openStore({ env: { SPOOL_TEST_STORE: 'memory' } })
  const both = await Promise.all([memory.takeLease({ ...row, epoch: 4 }), memory.takeLease({ ...row, epoch: 4 })])
  assert.deepEqual(both, [true, false])
  assert.equal(await memory.takeLease({ ...row, epoch: 3 }), false)
  assert.equal(await memory.takeLease({ ...row, epoch: 5 }), true)
  // In the database it is one statement, which compares and writes at once.
  const db = await database()
  try {
    const store = db.open()
    assert.equal(await store.takeLease({ ...row, epoch: 4 }), true)
    assert.equal(await store.takeLease({ ...row, epoch: 4 }), false)
    assert.equal(db.asked.length, 2)
    assert.match(db.asked[0], /WHERE leases\.epoch < EXCLUDED\.epoch RETURNING/)
    store.close()
  } finally { db.server.close() }
})
