/** Plans, prices and Stripe price IDs come from the architecture pricing config or env. */
import { readFileSync, statSync } from 'node:fs'
import { dirname, join, resolve } from 'node:path'
import { fileURLToPath } from 'node:url'

const here = dirname(fileURLToPath(import.meta.url))
const files = [
  join(here, '../pricing.json'),
  join(here, '../../pricing.json'),
]

function parse(text) {
  const value = JSON.parse(text)
  if (!value || typeof value !== 'object' || !Array.isArray(value.plans) || !value.plans.length) return null
  const plans = []
  for (const plan of value.plans) {
    if (!plan || typeof plan.id !== 'string' || !plan.id || typeof plan.name !== 'string' || !plan.name) return null
    const quotas = plan.quotas && typeof plan.quotas === 'object' && !Array.isArray(plan.quotas)
      ? plan.quotas
      : Number.isInteger(plan.included?.linked_repos) ? { factories: plan.included.linked_repos } : {}
    for (const amount of Object.values(quotas)) {
      if (!Number.isInteger(amount) || amount < 0) return null
    }
    plans.push({
      id: plan.id,
      name: plan.name,
      price: plan.price ?? (plan.monthly_usd > 0 ? { amount: plan.monthly_usd, currency: value.currency ?? 'usd', interval: 'month' } : null),
      stripePriceId: typeof plan.stripePriceId === 'string' ? plan.stripePriceId
        : typeof plan.stripe_price_id === 'string' ? plan.stripe_price_id : null,
      // Which settings hold the price of a month and of a year. No price ID stands in the file.
      priceEnv: { month: plan.stripe_price_monthly_env || '', year: plan.stripe_price_annual_env || '' },
      checkout: plan.checkout !== false,
      perSeat: plan.per_seat === true,
      minSeats: plan.per_seat === true && Number.isInteger(plan.min_seats) && plan.min_seats > 0 ? plan.min_seats : 1,
      quotas,
    })
  }
  const ids = new Set(plans.map(plan => plan.id))
  if (ids.size !== plans.length) return null
  const defaultPlan = typeof value.defaultPlan === 'string' && ids.has(value.defaultPlan)
    ? value.defaultPlan
    : plans.find(plan => !plan.stripePriceId)?.id ?? plans[0].id
  return { plans, defaultPlan }
}

// loadPricing runs on every request, so each env text keeps one parsed result while it is byte-for-byte identical.
const envCache = {
  pricing: { text: null, loaded: null },
  priceIds: { text: null, value: {} },
}

function priceIds(env) {
  const text = env.STRIPE_PRICE_IDS
  if (!text) return {}
  const cache = envCache.priceIds
  if (cache.text !== text) {
    cache.text = text
    try {
      const value = JSON.parse(text)
      cache.value = value && typeof value === 'object' && !Array.isArray(value) ? value : {}
    } catch { cache.value = {} }
  }
  return cache.value
}

// A parsed file is reused while its inode, size, mtime and ctime are unchanged; the map is LRU and bounded.
const parsed = new Map()
const most = 16

function file(path) {
  const key = resolve(path)
  let stats
  try { stats = statSync(key) } catch (error) {
    parsed.delete(key)
    throw error
  }
  const same = `${stats.ino}:${stats.size}:${stats.mtimeMs}:${stats.ctimeMs}`
  const hit = parsed.get(key)
  if (hit) {
    parsed.delete(key)
    parsed.set(key, hit)
    if (hit.same === same) return hit.pricing
  }
  const pricing = parse(readFileSync(key, 'utf8'))
  parsed.set(key, { same, pricing })
  if (parsed.size > most) parsed.delete(parsed.keys().next().value)
  return pricing
}

export function loadPricing({ env = process.env, read = readFileSync, pricing } = {}) {
  const loaded = pricing ?? (() => {
    const text = env.SPOOL_PRICING
    if (typeof text === 'string' && text.trim()) {
      const cache = envCache.pricing
      if (cache.text !== text) {
        cache.text = text
        // An invalid text is cached as an invalid result and keeps answering no pricing.
        try { cache.loaded = parse(text) } catch { cache.loaded = null }
      }
      return cache.loaded
    }
    const named = env.SPOOL_PRICING_FILE
    for (const path of [named, ...files].filter(Boolean)) {
      try { return read === readFileSync ? file(path) : parse(read(path, 'utf8')) } catch { /* The architecture file may not have landed. */ }
    }
    return null
  })()
  if (!loaded) return null
  const fromEnv = priceIds(env)
  const paid = loaded.plans.filter(plan => plan.price && plan.price.amount)
  const set = name => (name && typeof env[name] === 'string' && env[name]) || null
  return {
    defaultPlan: loaded.defaultPlan,
    plans: loaded.plans.map(plan => {
      const month = (typeof fromEnv[plan.id] === 'string' && fromEnv[plan.id])
        || plan.stripePriceId || set(plan.priceEnv?.month)
        || (paid.length === 1 && plan.id === paid[0].id && typeof env.STRIPE_PRICE_ID === 'string' ? env.STRIPE_PRICE_ID : null)
      return { checkout: true, perSeat: false, minSeats: 1, ...plan, stripePriceId: month, prices: { month, year: set(plan.priceEnv?.year) } }
    }),
  }
}

export function planById(pricing, id) {
  return pricing?.plans.find(plan => plan.id === id) ?? null
}

export function planByPrice(pricing, priceId) {
  return (priceId && pricing?.plans.find(plan => Object.values(plan.prices).includes(priceId))) || null
}
