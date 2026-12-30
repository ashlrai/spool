import { readFileSync } from 'node:fs'
import { dirname, join } from 'node:path'
import { fileURLToPath } from 'node:url'
import { fail, json } from '../lib/cloud.mjs'
import { checkQuota, currentSession, pricingOf, readEntitlement, subscribed } from '../lib/account.mjs'
import { guard, runtime } from '../lib/runtime.mjs'

// The raw pricing config sits where site/lib/pricing.mjs looks for it.
const files = [
  join(dirname(fileURLToPath(import.meta.url)), '../pricing.json'),
  join(dirname(fileURLToPath(import.meta.url)), '../../pricing.json'),
]

function rawConfig({ env, read = readFileSync }) {
  if (typeof env.SPOOL_PRICING === 'string' && env.SPOOL_PRICING.trim()) {
    try { return JSON.parse(env.SPOOL_PRICING) } catch { return null }
  }
  for (const path of [env.SPOOL_PRICING_FILE, ...files].filter(Boolean)) {
    try { return JSON.parse(read(path, 'utf8')) } catch { /* The next file may have it. */ }
  }
  return null
}

// The included-usage fields adapters/pricing_catalog.py shows. Stripe ids and env values stay out.
const INCLUDED = ['hosted_factory_hours', 'agent_runs', 'compute_minutes', 'linked_repos']

function priceText(plan, period) {
  if (plan.contact) return 'contact'
  const interval = period === 'monthly' ? 'month' : 'year'
  const amount = plan[`${period}_usd`] ?? (plan.price?.interval === interval ? plan.price.amount : undefined)
  if (amount == null || amount < 0) return 'contact'
  if (amount === 0 && plan.billing?.usage && !plan.billing?.plan) return '$0 plus meters'
  const text = `$${amount}` + (plan.per_seat ?? plan.perSeat ? ' a seat' : '')
  return amount ? `${text} a ${interval}` : text
}

function includedOf(plan) {
  const row = plan.included
  if (row && typeof row === 'object' && !Array.isArray(row)) {
    const out = {}
    for (const key of INCLUDED) if (key in row) out[key] = row[key]
    return out
  }
  return Number.isInteger(plan.quotas?.factories) ? { linked_repos: plan.quotas.factories } : {}
}

export function handler(options = {}) {
  return async function GET(request) {
    const ctx = runtime(options)
    const blocked = await guard(request, '/api/account', 'GET', ctx)
    if (blocked) return blocked
    const current = await currentSession(request, ctx.store, ctx.now(), ctx.env.SESSION_SECRET)
    if (!current) return fail('Sign in required', 401)
    const pricing = pricingOf({ env: ctx.env, pricing: options.pricing, read: options.read })
    const entitlement = await readEntitlement(ctx.store, current.user.user_id, pricing)
    const factories = await ctx.store.factories(current.user.user_id)
    const quotas = {}
    const plan = pricing?.plans.find(item => item.id === entitlement.planId)
    if (plan) {
      for (const name of Object.keys(plan.quotas)) quotas[name] = await checkQuota(ctx.store, current.user.user_id, name, pricing)
    }
    // Injected test pricing is already normalized; otherwise read the raw config for the catalog fields.
    const config = options.pricing ?? rawConfig({ env: ctx.env, read: options.read })
    const byId = new Map((config?.plans ?? []).map(item => [item.id, item]))
    const billed = Boolean(config?.byo_compute_billed)
    return json({
      user: { login: current.user.login, name: current.user.name },
      csrf: current.session.csrf,
      plan: { id: entitlement.planId, name: entitlement.planName, status: entitlement.status, subscribed: subscribed(entitlement.stripeSubscriptionId, entitlement.status) },
      plans: (pricing?.plans ?? []).map(item => {
        const source = byId.get(item.id) ?? item
        return {
          id: item.id,
          name: item.name,
          price: item.price,
          paid: Boolean(item.stripePriceId),
          monthly: priceText(source, 'monthly'),
          annual: priceText(source, 'annual'),
          per_seat: Boolean(source.per_seat ?? source.perSeat),
          min_seats: source.min_seats ?? source.minSeats ?? 1,
          hosted_factory: Boolean(source.hosted_factory),
          included: includedOf(source),
          failover: Boolean(source.failover),
          checkout_available: {
            month: Boolean(item.checkout) && Boolean(item.prices?.month),
            year: Boolean(item.checkout) && Boolean(item.prices?.year),
          },
          byo_compute_billed: billed,
        }
      }),
      byo_compute_billed: billed,
      factories: factories.map(({ factory_id }) => ({ id: factory_id, name: factory_id })),
      quotas,
    })
  }
}
export const GET = handler()
