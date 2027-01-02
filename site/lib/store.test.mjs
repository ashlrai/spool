import test from 'node:test'
import assert from 'node:assert/strict'
import { execFileSync } from 'node:child_process'
import { copyFileSync, mkdirSync, mkdtempSync, readFileSync, readdirSync, rmSync } from 'node:fs'
import { tmpdir } from 'node:os'
import { dirname, join, relative, resolve } from 'node:path'
import { fileURLToPath, pathToFileURL } from 'node:url'
import { openStore } from './store.mjs'

const site = resolve(dirname(fileURLToPath(import.meta.url)), '..')
const env = { DATABASE_URL: 'postgres://nobody@ep-test.eu-central-1.aws.neon.tech/spool' }

/** A database that knows which tables it has and which of them keep their rows to
 * themselves, and refuses to make one twice. */
function database(down = []) {
  const tables = new Set(), closed = new Set(), columns = new Map(), asked = []
  const fetcher = async (url, { body }) => {
    const { query } = JSON.parse(body)
    asked.push(query)
    if (down.shift()) return new Response('', { status: 500 })
    if (query.includes('pg_class')) return Response.json({ rows: [...tables].map(name => ({ name, closed: closed.has(name), columns: columns.get(name) ?? '' })) })
    const [, sure, made] = /^create table (if not exists )?(\w+)/i.exec(query) ?? []
    if (made && tables.has(made) && !sure) return new Response('', { status: 400 })
    if (made) tables.add(made)
    const about = /^(?:alter table|create policy \w+ on) (\w+)/i.exec(query)?.[1]
    if (about && !tables.has(about)) return new Response('', { status: 400 })
    if (/enable row level security$/.test(query)) closed.add(about)
    const [, added] = /add column if not exists (\w+)/.exec(query) ?? []
    if (added) columns.set(about, `${columns.get(about) ?? ''} ${added}`)
    return Response.json({ rows: [] })
  }
  // With a function of its own to ask, each is a process of its own.
  return { tables, closed, asked, fetcher, open: () => openStore({ env, fetcher: (...args) => fetcher(...args) }) }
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
  const db = database()
  await db.open().ready()
  assert.ok(['users', 'leases', 'webhook_events', 'checkpoints'].every(name => db.tables.has(name)), [...db.tables].join())
  db.asked.length = 0
  // And its requests look for them once, all together.
  for (let i = 0; i < 3; i++) await openStore({ env, fetcher: db.fetcher }).ready()
  assert.equal(db.asked.length, 1, db.asked.join('\n'))
  // Tables that came later are added, and nothing else is touched.
  db.tables.delete('checkpoints')
  db.asked.length = 0
  await db.open().ready()
  assert.deepEqual(db.asked.slice(1).map(text => text.split('(')[0].trim()), ['create table if not exists checkpoints', 'alter table checkpoints enable row level security'])
})

test('no table shows its rows to anybody but its owner, also one that was there before', async () => {
  const db = database()
  await db.open().ready()
  assert.deepEqual([...db.tables].filter(name => !db.closed.has(name)), [])
  // A database from before that rule gets it once, and nothing else.
  for (const name of ['sessions', 'checkpoints']) db.closed.delete(name)
  db.asked.length = 0
  await db.open().ready()
  assert.deepEqual(db.asked.slice(1), ['sessions', 'checkpoints'].map(name => `alter table ${name} enable row level security`))
  // Whoever may not change that can sign in all the same, and the log says so.
  db.closed.delete('sessions')
  const said = []
  const { error } = console
  console.error = (...words) => said.push(words.join(' '))
  try { await openStore({ env, fetcher: (url, options) => options.body.includes('alter table') ? new Response('', { status: 400 }) : db.fetcher(url, options) }).ready() } finally { console.error = error }
  assert.deepEqual(said, ['The table sessions may show its rows to others: no reason given'])
})

test('a database that was away for a moment is asked again', async () => {
  const store = database([true]).open()
  await assert.rejects(store.ready())
  await store.ready()
})

test('of two computers that ask for one epoch, only one gets the lease', async () => {
  const row = { user_id: 'u', factory_id: 'f', holder: 'u' }
  const memory = openStore({ env: { SPOOL_TEST_STORE: 'memory' } })
  const both = await Promise.all([memory.takeLease({ ...row, epoch: 4 }), memory.takeLease({ ...row, epoch: 4 })])
  assert.deepEqual(both, [true, false])
  assert.equal(await memory.takeLease({ ...row, epoch: 3 }), false)
  assert.equal(await memory.takeLease({ ...row, epoch: 5 }), true)
  // In the database it is one statement, which compares and writes at once.
  const asked = []
  const store = openStore({ env, fetcher: async (url, { body }) => {
    asked.push(JSON.parse(body))
    return Response.json({ rows: asked.length === 1 ? [{ epoch: '4' }] : [] })
  } })
  assert.equal(await store.takeLease({ ...row, epoch: 4 }), true)
  assert.equal(await store.takeLease({ ...row, epoch: 4 }), false)
  assert.equal(asked.length, 2)
  assert.match(asked[0].query, /WHERE leases\.epoch < EXCLUDED\.epoch RETURNING/)
})

test('the Neon HTTP transport replaces the complete endpoint label, preserving its region and cell', async () => {
  for (const [host, expected] of [
    ['ep-fixture.eu-central-1.aws.neon.tech', 'https://api.eu-central-1.aws.neon.tech/sql'],
    ['ep-fixture-pooler.us-east-2.aws.neon.tech', 'https://api.us-east-2.aws.neon.tech/sql'],
    ['ep-fixture-pooler.c-2.us-east-2.aws.neon.tech', 'https://api.c-2.us-east-2.aws.neon.tech/sql'],
    ['api.eu-central-1.aws.neon.tech', 'https://api.eu-central-1.aws.neon.tech/sql'],
    ['ep-fixture.eastus2.azure.neon.tech', 'https://api.eastus2.azure.neon.tech/sql'],
  ]) {
    const env = {DATABASE_URL: 'postgresql://synthetic@' + host + '/fixture?sslmode=require'}
    const asked = []
    const store = openStore({env, fetcher: async (url, options) => {
      asked.push(url)
      assert.equal(url, expected)
      assert.equal(options.method, 'POST')
      assert.equal(options.headers['Neon-Connection-String'], env.DATABASE_URL)
      assert.equal(options.redirect, 'error')
      assert.deepEqual(JSON.parse(options.body), {query: 'SELECT * FROM users WHERE user_id = $1', params: ['synthetic']})
      return Response.json({rows: [{user_id: 'synthetic'}]})
    }})
    assert.deepEqual(await store.userById('synthetic'), {user_id: 'synthetic'})
    assert.deepEqual(asked, [expected])
  }
})

test('unrecognised or malformed Neon configuration never constructs an HTTP destination', () => {
  for (const host of ['example.neon.tech', 'ep-fixture..eu-central-1.aws.neon.tech',
    'ep-fixture.unknown.aws.neon.tech', 'console.neon.tech', 'ep-fixture.eu-central-1.aws.neon.tech.']) {
    const env = {DATABASE_URL: 'postgresql://synthetic@' + host + '/fixture'}
    assert.equal(openStore({env, fetcher: () => assert.fail('no external requests')}), null)
  }
  assert.equal(openStore({env: {DATABASE_URL: 'postgresql://'}, fetcher: () => assert.fail('no external requests')}), null)
})
