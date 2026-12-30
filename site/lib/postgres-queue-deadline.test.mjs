import test from 'node:test'
import assert from 'node:assert/strict'
import { createHash, createHmac, pbkdf2Sync, randomBytes } from 'node:crypto'
import { createServer } from 'node:net'
import { postgres } from './postgres.mjs'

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

/** Each statement that reached the stand-in gets a way to let its answer go. */
const held = () => {
  const pending = []
  return {
    pending,
    answer(socket, send) { pending.push(() => send(Buffer.concat([say('C', 'SELECT 0'), READY]))) },
    async wait(count) { while (pending.length < count) await new Promise(done => setTimeout(done, 5)) },
  }
}
const sleep = ms => new Promise(done => setTimeout(done, ms))

test('a statement whose deadline ends while it waits never reaches the database', async () => {
  const { pending, answer, wait } = held()
  const { seen, url, close } = await standIn({ answer })
  try {
    const query = postgres(url(), { limit: 300 })
    const at = Date.now()
    const first = query('SELECT 1')
    const second = query('UPDATE plan SET done = true')
    const third = query('SELECT 2')
    const late = promise => assert.rejects(promise, code('time')).then(() => Date.now() - at)
    const firstLate = late(first), secondLate = late(second), thirdLate = late(third)
    for (const elapsed of await Promise.all([secondLate, thirdLate])) {
      assert.ok(elapsed >= 250 && elapsed <= 1500, `waited ${elapsed} ms`)
    }
    // The held one runs into the same deadline, and the lapsed ones still never leave.
    assert.ok((await firstLate) >= 250)
    await sleep(50)
    assert.deepEqual(seen.statements, ['SELECT 1'])
    assert.equal(seen.lines, 1)
    // A statement given afterwards gets a new line and a deadline of its own.
    const next = query('SELECT 9')
    await wait(2)
    pending[1]()
    assert.deepEqual(await next, [])
    assert.equal(seen.lines, 2)
  } finally { close() }
})

test('a statement that reaches its turn gets only the time that remains', async () => {
  const { pending, answer, wait } = held()
  const { seen, url, close } = await standIn({ answer })
  try {
    const query = postgres(url(), { limit: 300 })
    const at = Date.now()
    const first = query('SELECT 1')
    const second = query('UPDATE plan SET done = true')
    await wait(1)
    await sleep(Math.max(0, 200 - (Date.now() - at)))
    pending[0]()
    await first
    const began = Date.now()
    await assert.rejects(second, code('time'))
    const ran = Date.now() - began
    assert.ok(ran >= 50 && ran <= 500, `ran ${ran} ms`)
    assert.ok(Date.now() - at >= 250)
    assert.deepEqual(seen.statements, ['SELECT 1', 'UPDATE plan SET done = true'])
    // A statement given afterwards gets a new line and a deadline of its own.
    const next = query('SELECT 9')
    await wait(3)
    pending[2]()
    assert.deepEqual(await next, [])
    assert.equal(seen.lines, 2)
  } finally { close() }
})
