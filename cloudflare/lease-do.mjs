// The writer lease and container of one hosted factory.
//
// One Durable Object per factory, reached through getByName(factory id) at
// /factories/{id}/… It is the only place an epoch is granted, so two hosts
// cannot both write: a claim while another host's lease has time left is
// refused. A claim starts the container inside the same transaction and
// before the epoch is granted, so an idle shutdown cannot race a takeover.
// Seconds in, milliseconds out; docs/cloud.md is the contract.
//
// Deploys need the Workers Paid plan and a wrangler config binding the
// class to FACTORY_LEASE, a container image and SPOOL_LEASE_TOKEN.

import { DurableObject } from 'cloudflare:workers'

// Seconds on the wire and in storage; docs/cloud.md counts in seconds.
const DEFAULT_TTL = 25 // Offline
const MAX_TTL = 300
const now = () => Date.now() / 1000

const json = (body, status = 200) => Response.json(body, { status })
const validHost = host => typeof host === 'string' && /^[a-z0-9][a-z0-9_-]{0,63}$/i.test(host)
const validEpoch = epoch => Number.isInteger(epoch) && epoch >= 0

async function allowed(request, env) {
  // Without a bound secret only code inside this account can reach the
  // object; a bound secret must match, compared without a length leak.
  if (!env.SPOOL_LEASE_TOKEN) return true
  const header = request.headers.get('Authorization') ?? ''
  const encode = text => crypto.subtle.digest('SHA-256', new TextEncoder().encode(text))
  return crypto.subtle.timingSafeEqual(
    await encode(`Bearer ${env.SPOOL_LEASE_TOKEN}`), await encode(header))
}

async function body(request) {
  const text = await request.text()
  if (text.length > 4096) return null
  try {
    const data = JSON.parse(text)
    return data !== null && typeof data === 'object' && !Array.isArray(data) ? data : null
  } catch {
    return null
  }
}

export class FactoryLease extends DurableObject {
  async #lease() {
    const lease = await this.ctx.storage.get('lease')
    return lease ?? { holder: null, epoch: 0, since: 0, until: 0 }
  }

  #container() {
    // Present only while this class is bound to a container image.
    return this.ctx.container ?? null
  }

  #start() {
    const container = this.#container()
    if (container && !container.running) {
      container.start({ enableInternet: true })
      return 'starting'
    }
    return container?.running ? 'running' : 'stopped'
  }

  async #claim(host, ttl) {
    return this.ctx.storage.transaction(async () => {
      const lease = await this.#lease()
      const at = now()
      if (lease.holder !== null && lease.holder !== host && lease.until > at) {
        return json({ error: 'lease_held', holder: lease.holder, epoch: lease.epoch }, 409)
      }
      const state = this.#start() // The container starts first.
      const same = lease.holder === host
      const next = {
        holder: host,
        epoch: same ? lease.epoch : lease.epoch + 1,
        since: same ? lease.since : at,
        until: at + ttl,
      }
      await this.ctx.storage.put('lease', next) // Then the epoch is granted.
      return json({ ...next, container: state })
    })
  }

  async #renew(host, epoch, ttl) {
    return this.ctx.storage.transaction(async () => {
      const lease = await this.#lease()
      if (lease.holder !== host || lease.epoch !== epoch || lease.until <= now()) {
        return json({ error: 'not_holder', holder: lease.holder, epoch: lease.epoch }, 409)
      }
      lease.until = now() + ttl
      await this.ctx.storage.put('lease', lease)
      return json({ holder: host, epoch, until: lease.until })
    })
  }

  async #release(host, epoch) {
    return this.ctx.storage.transaction(async () => {
      const lease = await this.#lease()
      if (lease.holder !== host || lease.epoch !== epoch) {
        return json({ error: 'not_holder', holder: lease.holder, epoch: lease.epoch }, 409)
      }
      await this.ctx.storage.put('lease', { ...lease, holder: null, until: 0 })
      return json({ released: true, epoch })
    })
  }

  async #stop(host, force) {
    const lease = await this.#lease()
    // The host that writes is never idle-stopped out from under itself.
    if (lease.holder === host && lease.until > now() && force !== true) {
      return json({ error: 'writer_running', holder: host, epoch: lease.epoch }, 409)
    }
    const container = this.#container()
    if (container?.running) {
      container.signal(15) // SIGTERM: let the brain checkpoint first.
      return json({ state: 'stopping' })
    }
    return json({ state: 'stopped' })
  }

  async fetch(request) {
    const url = new URL(request.url)
    if (request.method === 'GET' && url.pathname === '/status') {
      const lease = await this.#lease()
      return json({ ...lease, container: this.#container()?.running ? 'running' : 'stopped' })
    }
    if (request.method !== 'POST') return json({ error: 'not_found' }, 404)
    const data = await body(request)
    if (data === null) return json({ error: 'invalid_body' }, 400)
    const ttl = Math.min(MAX_TTL,
      validEpoch(data.ttl_seconds) ? data.ttl_seconds : DEFAULT_TTL)
    if (url.pathname === '/container/start') return json({ state: this.#start() })
    if (!validHost(data.host)) return json({ error: 'invalid_host' }, 400)
    switch (url.pathname) {
      case '/claim':
        return this.#claim(data.host, ttl)
      case '/renew':
        return validEpoch(data.epoch)
          ? this.#renew(data.host, data.epoch, ttl)
          : json({ error: 'invalid_epoch' }, 400)
      case '/release':
        return validEpoch(data.epoch)
          ? this.#release(data.host, data.epoch)
          : json({ error: 'invalid_epoch' }, 400)
      case '/container/stop':
        return this.#stop(data.host, data.force)
      default:
        return json({ error: 'not_found' }, 404)
    }
  }
}

export default {
  async fetch(request, env) {
    if (!(await allowed(request, env))) return json({ error: 'unauthorized' }, 401)
    const url = new URL(request.url)
    const match = /^\/factories\/([A-Za-z0-9][A-Za-z0-9_-]{0,63})(\/[a-z/]+)$/
      .exec(url.pathname)
    if (!match) return json({ error: 'not_found' }, 404)
    const stub = env.FACTORY_LEASE.getByName(match[1])
    return stub.fetch(new Request(new URL(match[2], url), request))
  },
}
