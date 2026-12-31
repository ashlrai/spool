/** The server accepts only an already scoped, readied browser store. No general database client. */
const operations = [
  'ready', 'hitLimit', 'saveOauth', 'takeOauth', 'userByGithub', 'userById',
  'upsertUser', 'createSession', 'sessionByHash', 'deleteSession',
]

export function exactRecord(object, keys) {
  return object && [Object.prototype, null].includes(Object.getPrototypeOf(object))
    && Reflect.ownKeys(object).length === keys.length
    && keys.every(key => Object.hasOwn(Object.getOwnPropertyDescriptor(object, key) ?? {}, 'value'))
}

export function browserStore(input, scope, active) {
  if (!exactRecord(input, operations) || !operations.every(key => typeof input[key] === 'function')) return null
  const store = Object.fromEntries(operations.map(key => [key, input[key]]))
  let readiness
  const check = () => { if (!active()) throw new Error('Invitation ended') }
  const call = (name, ...args) => {
    check()
    return store[name](...args)
  }
  const live = (row, now) => row && Number.isSafeInteger(row.expires_at)
    && row.expires_at > Math.floor(now / 1000) && row.expires_at <= scope.until

  // Only this facade reaches the wrapper. Account information about plans and machines
  // is always empty here, so those tables and services are outside the store contract.
  return {
    async ready() {
      check()
      readiness ??= Promise.resolve(store.ready(scope))
      if (await readiness !== true) throw new Error('Store unavailable')
      check()
    },
    async hitLimit(...args) {
      const count = await call('hitLimit', ...args)
      if (!Number.isSafeInteger(count) || count < 1) throw new Error('Limit unavailable')
      return count
    },
    saveOauth: row => call('saveOauth', { ...row, expires_at: Math.min(row.expires_at, scope.until) }),
    async takeOauth(state, now) {
      const row = await call('takeOauth', state, now)
      return live(row, now) && row.state === state && row.next === '/account' ? row : null
    },
    userByGithub: id => call('userByGithub', id),
    userById: id => call('userById', id),
    upsertUser: row => call('upsertUser', row),
    createSession: row => call('createSession', row),
    async sessionByHash(hash, now) {
      const row = await call('sessionByHash', hash, now)
      return live(row, now) && row.session_hash === hash ? row : null
    },
    // Keep deletion available for an in-flight callback that must undo issuance after withdrawal.
    deleteSession: hash => store.deleteSession(hash),
    entitlement: async () => null,
    factories: async () => [],
    usage: async () => 0,
  }
}
