/* The public pricing page. It reads site/pricing.json and names Stripe env vars, never a price id. */
import { readFileSync } from 'node:fs'
import { join } from 'node:path'

const safe = text => String(text).replace(/[&<>"]/g, sign => ({ '&': '&amp;', '<': '&lt;', '>': '&gt;', '"': '&quot;' })[sign])

export function load(root) {
  return JSON.parse(readFileSync(join(root, 'site/pricing.json'), 'utf8'))
}

function money(amount) {
  if (amount == null) return 'Contact'
  if (amount === 0) return '$0'
  return `$${amount}`
}

function included(plan) {
  const row = plan.included
  const parts = []
  if (row.hosted_factory_hours) parts.push(`${row.hosted_factory_hours} hosted factory hours`)
  if (row.agent_runs) parts.push(`${row.agent_runs} agent runs`)
  if (row.compute_minutes) parts.push(`${row.compute_minutes} compute minutes`)
  if (row.linked_repos) parts.push(`${row.linked_repos} linked repos`)
  if (row.seats) parts.push(`${row.seats} seat${row.seats === 1 ? '' : 's'}`)
  return parts.length ? parts.join(', ') : 'none'
}

function priceLine(plan) {
  if (plan.monthly_usd == null) return 'Contact'
  const seat = plan.per_seat ? ' a seat' : ''
  return `${money(plan.monthly_usd)}${seat} a month, or ${money(plan.annual_usd)}${seat} a year`
}

function envNames(plan) {
  return [plan.stripe_price_monthly_env, plan.stripe_price_annual_env].filter(Boolean)
}

export function html(config) {
  const plans = config.plans.map(plan => {
    const names = envNames(plan)
    const stripe = names.length
      ? `<p>Stripe prices come from ${names.map(safe).join(' and ')}.</p>`
      : '<p>This plan has no Stripe price.</p>'
    return `<article data-plan="${safe(plan.id)}">
<h2>${safe(plan.name)}</h2>
<p>${safe(priceLine(plan))}.</p>
<p>Included each month: ${safe(included(plan))}.</p>
<p>Hosted factory: ${plan.hosted_factory ? 'yes' : 'no'}. Outcome charging: ${plan.billing.outcome ? 'on' : 'off'}.</p>
${stripe}
</article>`
  }).join('\n')
  return `<main id="content" class="pricing">
<h1>Spool Cloud pricing</h1>
<p>Local stays free. Paid plans keep a factory running when the laptop is closed. A year is ${safe(config.annual_months_charged)} months of the monthly price.</p>
<p>Bring your own compute is not billed. Outcome charging is off.</p>
${plans}
</main>`
}

export function markdown(config) {
  const plans = config.plans.map(plan => {
    const names = envNames(plan)
    const stripe = names.length ? ` Stripe prices come from ${names.join(' and ')}.` : ' This plan has no Stripe price.'
    return `## ${plan.name}

${priceLine(plan)}. Included each month: ${included(plan)}. Hosted factory: ${plan.hosted_factory ? 'yes' : 'no'}. Outcome charging: ${plan.billing.outcome ? 'on' : 'off'}.${stripe}`
  }).join('\n\n')
  return `# Spool Cloud pricing

Local stays free. Paid plans keep a factory running when the laptop is closed. A year is ${config.annual_months_charged} months of the monthly price.

Bring your own compute is not billed. Outcome charging is off.

${plans}
`
}
