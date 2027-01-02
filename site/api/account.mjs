import { readFileSync } from 'node:fs'
import { dirname, join } from 'node:path'
import { fileURLToPath } from 'node:url'
import { fail, json } from '../lib/cloud.mjs'
import { checkQuota, currentSession, graceSeconds, mayBuy, pricingOf, readEntitlement, subscribed, withinGrace } from '../lib/account.mjs'
import { guard, runtime } from '../lib/runtime.mjs'
import { leaseOf } from './cloud/state.mjs'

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

// Match adapters/cloud_onboarding_state.py. The API stores no repository installation, so that step is left out.
const STARTED = new Set(['running', 'done', 'verified'])

// A paid period ending inside this window is worth warning about.
const PERIOD_ENDING = 72 * 3600

/** Payment and renewal warnings from the stored entitlement. `at` is the moment that matters; Stripe ids stay out. */
function billingNotices(row, now, env) {
  if (!row) return []
  const until = Number(row.until_at) || 0
  switch (row.status) {
    case 'past_due': {
      const graceEnd = until > 0 ? until + graceSeconds(env) : null
      const kind = graceEnd !== null && now >= graceEnd ? 'payment_grace_ended' : 'payment_failed'
      return [{ kind, action: 'payment_method', at: graceEnd }]
    }
    case 'unpaid':
      return [{ kind: 'payment_grace_ended', action: 'payment_method', at: null }]
    case 'paused':
      return [{ kind: 'subscription_paused', action: 'manage', at: null }]
    case 'incomplete':
      return [{ kind: 'payment_incomplete', action: 'manage', at: null }]
    case 'canceled':
    case 'incomplete_expired':
      return [{ kind: 'subscription_ended', action: 'choose_plan', at: null }]
    case 'active':
    case 'trialing': {
      if (!row.stripe_subscription_id || until <= 0) return []
      if (until <= now) return [{ kind: 'period_update_pending', action: 'manage', at: null }]
      if (until - now <= PERIOD_ENDING) return [{ kind: 'period_ending', action: 'manage', at: until }]
      return []
    }
    default:
      return []
  }
}

// A stored checkpoint that cannot be read counts as no started job.
function jobStarted(body) {
  try {
    const checkpoint = JSON.parse(body)
    if (!checkpoint || typeof checkpoint !== 'object') return false
    if (Array.isArray(checkpoint.runs) && checkpoint.runs.length) return true
    return Array.isArray(checkpoint.jobs) && checkpoint.jobs.some(job => STARTED.has(job?.status))
  } catch { return false }
}

async function onboardingState(store, userId, entitlement, factories, hosted, row, env, open) {
  const completed = ['sign_in']
  // A failed payment inside its grace period keeps the lease, so it keeps the setup steps too.
  const eligible = entitlement.status === 'active' || entitlement.status === 'trialing'
    || (entitlement.status === 'past_due' && withinGrace(row?.until_at, env))
  if (!eligible || !hosted) {
    const waiting = entitlement.status === 'incomplete'
    return {
      completed,
      next: waiting ? 'waiting_for_payment' : 'choose_plan',
      explanation: waiting
        ? 'Your payment is not confirmed yet. This usually takes a minute, and you need not pay again.'
        : open ? 'Choose a plan with a hosted factory. It keeps working when your computer is off.'
          : 'Spool Cloud is a private beta, and you cannot buy a plan yet.',
    }
  }
  completed.push('choose_plan')
  if (!factories.length) return {
    completed, next: 'create_factory',
    explanation: 'Link the factory on your computer. Run spool cloud login there, then spool cloud link in its folder.',
  }
  completed.push('create_factory')
  const rows = await Promise.all(factories.map(({ factory_id }) => store.checkpointOf(userId, factory_id)))
  const atWork = rows.some(row => row && jobStarted(row.body))
    || (await Promise.all(factories.map(({ factory_id }) => leaseOf(factory_id)))).some(Boolean)
  if (!atWork) return {
    completed, next: 'start_job',
    explanation: 'Start your first job on the computer that you linked. Add it to the queue there, then run spool service start queue work. It runs on that computer.',
  }
  completed.push('start_job')
  return { completed, next: 'complete', explanation: 'Your factory is at work.' }
}

export function handler(options = {}) {
  return async function GET(request) {
    const ctx = runtime(options)
    const blocked = await guard(request, '/api/account', 'GET', ctx)
    if (blocked) return blocked
    const current = await currentSession(request, ctx.store, ctx.now(), ctx.env.SESSION_SECRET)
    if (!current) return fail('Sign in required', 401)
    const pricing = pricingOf({ env: ctx.env, pricing: options.pricing, read: options.read })
    const userId = current.user.user_id
    const [row, factories] = await Promise.all([ctx.store.entitlement(userId), ctx.store.factories(userId)])
    // All that asks for this user's entitlement below gets the row read here.
    const store = Object.create(ctx.store)
    store.entitlement = async id => id === userId ? row : ctx.store.entitlement(id)
    const entitlement = await readEntitlement(store, userId, pricing)
    const plan = pricing?.plans.find(item => item.id === entitlement.planId)
    const names = plan ? Object.keys(plan.quotas) : []
    const checked = await Promise.all(names.map(name => checkQuota(store, userId, name, pricing)))
    const quotas = Object.fromEntries(names.map((name, index) => [name, checked[index]]))
    // Injected test pricing is already normalized; otherwise read the raw config for the catalog fields.
    const config = options.pricing ?? rawConfig({ env: ctx.env, read: options.read })
    const byId = new Map((config?.plans ?? []).map(item => [item.id, item]))
    const billed = Boolean(config?.byo_compute_billed)
    const open = mayBuy(current.user, ctx.env)
    // The catalog flag wins; without a catalog the adapter rule holds: every plan but local hosts one.
    const hosted = byId.get(entitlement.planId)?.hosted_factory ?? plan?.hosted_factory
      ?? (entitlement.planId != null && entitlement.planId !== 'local')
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
          paid: open && Boolean(item.stripePriceId),
          monthly: priceText(source, 'monthly'),
          annual: priceText(source, 'annual'),
          per_seat: Boolean(source.per_seat ?? source.perSeat),
          min_seats: source.min_seats ?? source.minSeats ?? 1,
          hosted_factory: Boolean(source.hosted_factory),
          included: includedOf(source),
          failover: Boolean(source.failover),
          checkout_available: {
            month: open && Boolean(item.checkout) && Boolean(item.prices?.month),
            year: open && Boolean(item.checkout) && Boolean(item.prices?.year),
          },
          byo_compute_billed: billed,
        }
      }),
      byo_compute_billed: billed,
      factories: factories.map(({ factory_id }) => ({ id: factory_id, name: factory_id })),
      quotas,
      billing_notices: billingNotices(row, Math.floor(ctx.now() / 1000), ctx.env),
      onboarding: await onboardingState(ctx.store, userId, entitlement, factories, hosted, row, ctx.env, open),
    })
  }
}
export const GET = handler()
