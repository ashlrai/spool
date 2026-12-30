/** The part of Postgres's own protocol that the account store needs, without a package.
 * One statement at a time, with its values beside it and never inside it. A statement has
 * no name, so a pooler that gives each one to another connection is fine. */
import { createHash, createHmac, pbkdf2 as derive, randomBytes, timingSafeEqual } from 'node:crypto'
import { connect as plain, isIP } from 'node:net'
import { rootCertificates, connect as secure } from 'node:tls'
import { promisify } from 'node:util'

const pbkdf2 = promisify(derive)
/** A function that slept can find its line cut without a word, so it takes a new one after this. */
const REST = 5000
/** Vercel ends a function after ten seconds. */
const LIMIT = 8000
const LARGEST = 32 << 20
const NUMBERS = new Set([21, 23, 26, 700, 701]), BOOL = 16

/** What went wrong, for whoever has to decide. It never holds a value or a password. */
class Refused extends Error {
  constructor(code) { super('store'); this.code = code }
}

const text = value => Buffer.from(String(value) + '\0', 'utf8')
const int16 = value => { const out = Buffer.alloc(2); out.writeInt16BE(value); return out }
const int32 = value => { const out = Buffer.alloc(4); out.writeInt32BE(value); return out }
const message = (type, ...parts) => {
  const body = Buffer.concat(parts)
  return Buffer.concat([Buffer.from(type), int32(body.length + 4), body])
}

function read(type, raw) {
  if (raw === null) return null
  if (NUMBERS.has(type)) return Number(raw)
  return type === BOOL ? raw === 't' : raw
}

/** Prove that both sides know the password, and tell it to nobody. */
async function scram(password, ask) {
  const nonce = randomBytes(18).toString('base64')
  const first = 'n=,r=' + nonce
  const answer = await ask('p', text('SCRAM-SHA-256'), int32(first.length + 3), Buffer.from('n,,' + first))
  const { r, s, i } = Object.fromEntries(answer.split(',').map(part => [part[0], part.slice(2)]))
  const rounds = Number(i)
  if (!r?.startsWith(nonce) || r === nonce || !s || !(rounds >= 4096 && rounds <= 1_000_000)) throw new Refused('answer')
  const salted = await pbkdf2(password.normalize('NFKC'), Buffer.from(s, 'base64'), rounds, 32, 'sha256')
  const hmac = (key, data) => createHmac('sha256', key).update(data).digest()
  const key = hmac(salted, 'Client Key')
  const last = 'c=biws,r=' + r
  const all = [first, answer, last].join(',')
  const proof = hmac(createHash('sha256').update(key).digest(), all).map((byte, at) => byte ^ key[at])
  const end = await ask('p', Buffer.from(`${last},p=${Buffer.from(proof).toString('base64')}`))
  const own = hmac(hmac(salted, 'Server Key'), all), theirs = Buffer.from(end.replace(/^v=/, ''), 'base64')
  if (own.length !== theirs.length || !timingSafeEqual(own, theirs)) throw new Refused('server')
}

function dial({ host, port, tls, ca, limit }) {
  return new Promise((done, stop) => {
    const failed = error => { socket.destroy(); stop(error) }
    const socket = plain({ host, port, timeout: limit }, () => {
      if (!tls) { socket.setTimeout(0); return done(socket) }
      socket.write(Buffer.concat([int32(8), int32(80877103)]))
      socket.once('data', reply => {
        if (reply.length !== 1 || reply[0] !== 83) return failed(new Refused('tls'))
        const wrapped = secure({
          socket, ...(isIP(host) ? {} : { servername: host }), minVersion: 'TLSv1.2',
          ...(ca ? { ca: [...rootCertificates, ca] } : {}),
        }, () => { socket.setTimeout(0); done(wrapped) })
        wrapped.once('error', failed)
      })
    })
    socket.once('error', failed)
    socket.once('timeout', () => failed(new Refused('time')))
    socket.setNoDelay(true)
  })
}

/** One line to the database, signed in. */
async function open(options) {
  const socket = await dial(options)
  let rest = Buffer.alloc(0), wants = null, broken = null
  const got = []
  const fail = error => { broken ??= error; wants?.failed(broken); wants = null; socket.destroy() }
  socket.on('error', () => fail(new Refused('line')))
  socket.on('close', () => fail(new Refused('line')))
  socket.on('data', data => {
    rest = rest.length ? Buffer.concat([rest, data]) : data
    while (rest.length >= 5) {
      const size = rest.readInt32BE(1)
      if (size < 4 || size > LARGEST) return fail(new Refused('size'))
      if (rest.length <= size) break
      got.push([String.fromCharCode(rest[0]), rest.subarray(5, size + 1)])
      rest = rest.subarray(size + 1)
    }
    if (wants && got.length) { const { done } = wants; wants = null; done(got.shift()) }
  })
  const next = () => new Promise((done, failed) => {
    if (got.length) done(got.shift())
    else if (broken) failed(broken)
    else wants = { done, failed }
  })
  /** The next message of one of these types. Notices and settings are for nobody here. */
  const until = async types => {
    for (;;) {
      const [type, body] = await next()
      if (type === 'E' && !types.includes('E')) {
        const code = body.toString('utf8').split('\0').find(part => part[0] === 'C')?.slice(1)
        throw new Refused(code)
      }
      if (types.includes(type)) return [type, body]
    }
  }

  const start = [int32(196608), text('user'), text(options.user), text('database'), text(options.database), Buffer.from([0])]
  const size = start.reduce((sum, part) => sum + part.length, 4)
  socket.write(Buffer.concat([int32(size), ...start]))
  const ask = async (type, ...parts) => {
    socket.write(message(type, ...parts))
    const [, body] = await until('R')
    if (![11, 12].includes(body.readInt32BE(0))) throw new Refused('answer')
    return body.toString('utf8', 4)
  }
  try {
    const [, body] = await until('R')
    const way = body.readInt32BE(0)
    // Only a way that never shows the password, or none where the database asks for none.
    if (way === 10 && body.toString('utf8', 4).split('\0').includes('SCRAM-SHA-256')) await scram(options.password, ask)
    else if (way !== 0) throw new Refused('sign-in')
    await until('Z')
  } catch (error) { socket.destroy(); throw error }

  return {
    alive: () => !broken,
    end() { socket.destroy() },
    hold: on => (on ? socket.ref() : socket.unref()),
    async query(statement, params) {
      socket.write(Buffer.concat([
        message('P', Buffer.from([0]), text(statement), int16(0)),
        message('B', Buffer.from([0, 0]), int16(0), int16(params.length), ...params.flatMap(value => {
          if (value === null || value === undefined) return [int32(-1)]
          const raw = Buffer.from(String(value), 'utf8')
          return [int32(raw.length), raw]
        }), int16(0)),
        message('D', Buffer.from('P\0')), message('E', Buffer.from([0]), int32(0)), message('S'),
      ]))
      let fields = [], failure = null
      const rows = []
      for (;;) {
        const [type, body] = await until('TDEZ')
        if (type === 'Z') break
        if (type === 'E') failure ??= new Refused(body.toString('utf8').split('\0').find(part => part[0] === 'C')?.slice(1))
        if (type === 'T') {
          fields = []
          for (let n = body.readInt16BE(0), at = 2; n > 0; n--) {
            const end = body.indexOf(0, at)
            fields.push([body.toString('utf8', at, end), body.readUInt32BE(end + 7)])
            at = end + 19
          }
        }
        if (type === 'D') {
          let at = 2
          rows.push(Object.fromEntries(fields.map(([name, kind]) => {
            const size = body.readInt32BE(at)
            const raw = size < 0 ? null : body.toString('utf8', at + 4, at + 4 + size)
            at += 4 + Math.max(size, 0)
            return [name, read(kind, raw)]
          })))
        }
      }
      if (failure) throw failure
      return rows
    },
  }
}

/** Where a URL leads. Outside of this computer the line is always encrypted, to a server whose
 * certificate is known. `ca` is for one that an authority of its own signed. */
export function place(url, ca) {
  const at = new URL(url.replace(/^postgres(ql)?:/, 'http:'))
  const host = at.hostname.replace(/^\[|\]$/g, '')
  return {
    host, port: Number(at.port) || 5432, ca: ca || undefined,
    tls: !['localhost', '127.0.0.1', '::1'].includes(host) || /^(require|verify-)/.test(at.searchParams.get('sslmode') ?? ''),
    user: decodeURIComponent(at.username), password: decodeURIComponent(at.password),
    database: decodeURIComponent(at.pathname.slice(1)) || decodeURIComponent(at.username),
  }
}

/** What a rested line may be asked once more after it was cut: one SELECT, alone, that
 * locks nothing, makes nothing and calls nothing that changes data. */
const safe = statement => {
  const sql = statement.trim()
  return /^select\b/i.test(sql) && !sql.includes(';')
    && !/\bfor\s+(?:no\s+key\s+update|key\s+share|update|share)\b/i.test(sql)
    && !/\binto\b/i.test(sql)
    && !/\b(?:nextval|setval|pg_notify|pg_advisory_\w+|pg_cancel_backend|pg_terminate_backend|dblink_\w+)\s*\(/i.test(sql)
}

/** A function that runs one statement after another. What went wrong ends its line, and the next one gets a new one. */
export function postgres(url, { ca, now = Date.now, limit = LIMIT } = {}) {
  const options = { ...place(url, ca), limit }
  let line = null, used = 0, turn = Promise.resolve()
  async function run(statement, params, late, over) {
    // Its deadline may have ended while it waited; then it never reaches the database.
    if (over()) throw new Refused('time')
    if (line && (!line.alive() || now() - used > REST)) { line.end(); line = null }
    // A line that had answered before and went quiet may be asked a read once more on a new one.
    let again = line !== null && safe(statement)
    let own = line
    const work = (async () => {
      for (;;) {
        own ??= await open(options)
        // Whoever asked was told that it did not work, so it must not happen now.
        if (over()) { own.end(); throw new Refused('time') }
        own.hold(true)
        try { return await own.query(statement, params) }
        catch (error) {
          if (!again || error.code !== 'line') throw error
          again = false
          own.end(); own = null
        }
      }
    })()
    try {
      const rows = await Promise.race([work, late])
      line = own; used = now(); line.hold(false)
      return rows
    } catch (error) {
      // After a mistake in a statement the line is as good as before.
      if (own?.alive() && /^[0-9A-Z]{5}$/.test(error.code)) { line = own; used = now(); line.hold(false) }
      else { line = null; own?.end(); work.catch(() => own?.end()) }
      throw error
    }
  }
  return (statement, params = []) => {
    // Waiting counts: the deadline starts when the statement is given, not when its turn comes.
    const began = now()
    let over = false, timer
    const late = new Promise((_, failed) => { timer = setTimeout(() => { over = true; failed(new Refused('time')) }, limit) })
    const ran = turn.then(() => run(statement, params, late, () => over || now() - began >= limit))
    turn = ran.catch(() => {})
    return Promise.race([ran, late]).finally(() => clearTimeout(timer))
  }
}
