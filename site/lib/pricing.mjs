/** Plans, prices and Stripe price IDs come from the architecture pricing config or env. */
import { readFileSync } from 'node:fs'
import { dirname, join } from 'node:path'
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
    const monthly = typeof plan.monthly_usd === 'number' ? plan.monthly_usd : null
    plans.push({
      id: plan.id,
      name: plan.name,
      price: plan.price ?? (monthly === null ? null : { amount: monthly, currency: 'usd', interval: 'month' }),
      stripePriceId: typeof plan.stripePriceId === 'string' ? plan.stripePriceId
        : typeof plan.stripe_price_id === 'string' ? plan.stripe_price_id : null,
      stripePriceIdAnnual: typeof plan.stripePriceIdAnnual === 'string' ? plan.stripePriceIdAnnual : null,
      stripeMonthlyEnv: typeof plan.stripe_price_monthly_env === 'string' ? plan.stripe_price_monthly_env : '',
      stripeAnnualEnv: typeof plan.stripe_price_annual_env === 'string' ? plan.stripe_price_annual_env : '',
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

function priceIds(env) {
  if (!env.STRIPE_PRICE_IDS) return {}
  try {
    const value = JSON.parse(env.STRIPE_PRICE_IDS)
    return value && typeof value === 'object' && !Array.isArray(value) ? value : {}
  } catch { return {} }
}

export function loadPricing({ env = process.env, read = readFileSync, pricing } = {}) {
  const loaded = pricing ?? (() => {
    if (typeof env.SPOOL_PRICING === 'string' && env.SPOOL_PRICING.trim()) {
      try { return parse(env.SPOOL_PRICING) } catch { return null }
    }
    const named = env.SPOOL_PRICING_FILE
    for (const path of [named, ...files].filter(Boolean)) {
      try { return parse(read(path, 'utf8')) } catch { /* The architecture file may not have landed. */ }
    }
    return null
  })()
  if (!loaded) return null
  const fromEnv = priceIds(env)
  const paid = loaded.plans.filter(plan => plan.price && plan.price.amount)
  return {
    defaultPlan: loaded.defaultPlan,
    plans: loaded.plans.map(plan => ({
      ...plan,
      stripePriceId: (typeof fromEnv[plan.id] === 'string' && fromEnv[plan.id])
        || plan.stripePriceId
        || (plan.stripeMonthlyEnv && typeof env[plan.stripeMonthlyEnv] === 'string' && env[plan.stripeMonthlyEnv])
        || (paid.length === 1 && plan.id === paid[0].id && typeof env.STRIPE_PRICE_ID === 'string' ? env.STRIPE_PRICE_ID : null),
      stripePriceIdAnnual: plan.stripePriceIdAnnual
        || (plan.stripeAnnualEnv && typeof env[plan.stripeAnnualEnv] === 'string' && env[plan.stripeAnnualEnv])
        || null,
    })),
  }
}

export function planById(pricing, id) {
  return pricing?.plans.find(plan => plan.id === id) ?? null
}
