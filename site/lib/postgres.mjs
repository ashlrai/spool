/** Postgres wire protocol for a DATABASE_URL. No driver package. */
import { createHash, createHmac, pbkdf2Sync, randomBytes, timingSafeEqual } from 'node:crypto'
import net from 'node:net'
import tls from 'node:tls'

const SSL_REQUEST = 80877103

function i32(n) {
  const buf = Buffer.alloc(4)
  buf.writeInt32BE(n)
  return buf
}
function i16(n) {
  const buf = Buffer.alloc(2)
  buf.writeInt16BE(n)
  return buf
}
function cstr(text) {
  return Buffer.concat([Buffer.from(String(text), 'utf8'), Buffer.from([0])])
}
function message(type, body) {
  return Buffer.concat([Buffer.from(type), i32(body.length + 4), body])
}
function xor(a, b) {
  const out = Buffer.alloc(a.length)
  for (let i = 0; i < a.length; i++) out[i] = a[i] ^ b[i]
  return out
}

export function parseDatabaseUrl(databaseUrl) {
  const url = new URL(databaseUrl)
  if (url.protocol !== 'postgres:' && url.protocol !== 'postgresql:') throw new Error('store')
  const sslmode = url.searchParams.get('sslmode') || 'require'
  return {
    host: url.hostname,
    port: Number(url.port || 5432),
    user: decodeURIComponent(url.username),
    password: decodeURIComponent(url.password),
    database: decodeURIComponent(url.pathname.replace(/^\//, '') || url.username),
    ssl: sslmode !== 'disable',
  }
}

function readCString(buf, offset) {
  const end = buf.indexOf(0, offset)
  if (end < 0) throw new Error('store')
  return { text: buf.subarray(offset, end).toString('utf8'), offset: end + 1 }
}

class Conn {
  constructor(socket) {
    this.socket = socket
    this.buf = Buffer.alloc(0)
    this.wait = null
    socket.on('data', chunk => {
      this.buf = Buffer.concat([this.buf, chunk])
      this.wait?.()
    })
    socket.on('error', err => this.wait?.(err))
    socket.on('close', () => this.wait?.(new Error('store')))
  }
  pull(n) {
    if (this.buf.length >= n) {
      const out = this.buf.subarray(0, n)
      this.buf = this.buf.subarray(n)
      return Promise.resolve(out)
    }
    return new Promise((resolve, reject) => {
      this.wait = err => {
        this.wait = null
        if (err) reject(err instanceof Error ? err : new Error('store'))
        else this.pull(n).then(resolve, reject)
      }
    })
  }
  async byte() {
    return (await this.pull(1))[0]
  }
  async packet() {
    const head = await this.pull(5)
    const len = head.readInt32BE(1)
    if (len < 4) throw new Error('store')
    const body = len === 4 ? Buffer.alloc(0) : await this.pull(len - 4)
    return { type: String.fromCharCode(head[0]), body }
  }
  send(data) {
    this.socket.write(data)
  }
}

async function openSocket(cfg) {
  const socket = await new Promise((resolve, reject) => {
    const plain = net.connect({ host: cfg.host, port: cfg.port }, () => resolve(plain))
    plain.on('error', reject)
  })
  if (!cfg.ssl) return socket
  socket.write(Buffer.concat([i32(8), i32(SSL_REQUEST)]))
  const answer = await new Promise((resolve, reject) => {
    socket.once('data', chunk => resolve(chunk))
    socket.once('error', reject)
  })
  if (answer[0] !== 0x53) {
    socket.destroy()
    throw new Error('store')
  }
  return await new Promise((resolve, reject) => {
    const secure = tls.connect({ socket, servername: cfg.host }, () => resolve(secure))
    secure.on('error', reject)
  })
}

async function scram(conn, password) {
  const clientNonce = randomBytes(18).toString('base64url')
  const bare = `n=,r=${clientNonce}`
  const first = `n,,${bare}`
  const mech = cstr('SCRAM-SHA-256')
  const payload = Buffer.from(first, 'utf8')
  conn.send(message('p', Buffer.concat([mech, i32(payload.length), payload])))
  const cont = await conn.packet()
  if (cont.type !== 'R' || cont.body.readInt32BE(0) !== 11) throw new Error('store')
  const serverFirst = cont.body.subarray(4).toString('utf8')
  const serverNonce = /(?:^|,)r=([^,]+)/.exec(serverFirst)?.[1]
  const salt = Buffer.from(/(?:^|,)s=([^,]+)/.exec(serverFirst)?.[1] ?? '', 'base64')
  const iterations = Number(/(?:^|,)i=(\d+)/.exec(serverFirst)?.[1])
  if (!serverNonce?.startsWith(clientNonce) || !salt.length || !Number.isInteger(iterations) || iterations < 1) {
    throw new Error('store')
  }
  const salted = pbkdf2Sync(password, salt, iterations, 32, 'sha256')
  const clientKey = createHmac('sha256', salted).update('Client Key').digest()
  const stored = createHash('sha256').update(clientKey).digest()
  const finalBare = `c=biws,r=${serverNonce}`
  const auth = `${bare},${serverFirst},${finalBare}`
  const proof = xor(clientKey, createHmac('sha256', stored).update(auth).digest()).toString('base64')
  conn.send(message('p', Buffer.from(`${finalBare},p=${proof}`, 'utf8')))
  const last = await conn.packet()
  if (last.type !== 'R' || last.body.readInt32BE(0) !== 12) throw new Error('store')
  const serverSig = Buffer.from((last.body.subarray(4).toString('utf8').match(/(?:^|,)v=([^,]+)/)?.[1]) ?? '', 'base64')
  const serverKey = createHmac('sha256', salted).update('Server Key').digest()
  const expect = createHmac('sha256', serverKey).update(auth).digest()
  if (serverSig.length !== expect.length || !timingSafeEqual(serverSig, expect)) throw new Error('store')
}

async function authenticate(conn, cfg) {
  for (;;) {
    const packet = await conn.packet()
    if (packet.type === 'E') throw new Error('store')
    if (packet.type !== 'R') continue
    const code = packet.body.readInt32BE(0)
    if (code === 0) return
    if (code === 3) {
      conn.send(message('p', cstr(cfg.password)))
      continue
    }
    if (code === 5) {
      const salt = packet.body.subarray(4, 8)
      const inner = createHash('md5').update(cfg.password + cfg.user).digest('hex')
      const outer = createHash('md5').update(Buffer.concat([Buffer.from(inner), salt])).digest('hex')
      conn.send(message('p', cstr('md5' + outer)))
      continue
    }
    if (code === 10) {
      await scram(conn, cfg.password)
      continue
    }
    if (code === 11 || code === 12) continue
    throw new Error('store')
  }
}

async function untilReady(conn) {
  for (;;) {
    const packet = await conn.packet()
    if (packet.type === 'Z') return
    if (packet.type === 'E') throw new Error(packet.body.toString('utf8'))
  }
}

function rowsFrom(fields, data) {
  return data.map(values => Object.fromEntries(fields.map((name, i) => [name, values[i]])))
}

export async function connect(databaseUrl) {
  const cfg = parseDatabaseUrl(databaseUrl)
  const socket = await openSocket(cfg)
  const conn = new Conn(socket)
  const startup = Buffer.concat([
    i32(196608),
    cstr('user'), cstr(cfg.user),
    cstr('database'), cstr(cfg.database),
    Buffer.from([0]),
  ])
  conn.send(Buffer.concat([i32(startup.length + 4), startup]))
  await authenticate(conn, cfg)
  await untilReady(conn)
  return {
    async query(text, params = []) {
      const parse = Buffer.concat([cstr(''), cstr(text), i16(0)])
      const bindParts = [cstr(''), cstr(''), i16(0), i16(params.length)]
      for (const param of params) {
        if (param === null || param === undefined) bindParts.push(i32(-1))
        else {
          const value = Buffer.from(String(param), 'utf8')
          bindParts.push(i32(value.length), value)
        }
      }
      bindParts.push(i16(0))
      conn.send(Buffer.concat([
        message('P', parse),
        message('B', Buffer.concat(bindParts)),
        message('D', Buffer.concat([Buffer.from('P'), cstr('')])),
        message('E', Buffer.concat([cstr(''), i32(0)])),
        message('S', Buffer.alloc(0)),
      ]))
      const fields = []
      const data = []
      let error = null
      for (;;) {
        const packet = await conn.packet()
        if (packet.type === 'T') {
          fields.length = 0
          let offset = 2
          const count = packet.body.readInt16BE(0)
          for (let i = 0; i < count; i++) {
            const name = readCString(packet.body, offset)
            fields.push(name.text)
            offset = name.offset + 18
          }
        } else if (packet.type === 'D') {
          const count = packet.body.readInt16BE(0)
          let offset = 2
          const values = []
          for (let i = 0; i < count; i++) {
            const len = packet.body.readInt32BE(offset)
            offset += 4
            if (len < 0) values.push(null)
            else {
              values.push(packet.body.subarray(offset, offset + len).toString('utf8'))
              offset += len
            }
          }
          data.push(values)
        } else if (packet.type === 'E') error = packet.body.toString('utf8')
        else if (packet.type === 'Z') {
          if (error) throw new Error(error)
          return rowsFrom(fields, data)
        }
      }
    },
    close() { socket.end() },
  }
}
